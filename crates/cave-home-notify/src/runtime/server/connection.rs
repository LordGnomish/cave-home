// SPDX-License-Identifier: Apache-2.0
//! The connections of the server: how many there are, and how long it waits
//! for somebody who does not read.

use parking_lot::Mutex;
use socket2::SockRef;
use std::collections::HashMap;
use std::hash::Hash;
use std::io;
use std::net::{IpAddr, Ipv6Addr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::{Sleep, sleep};

/// Places, of which there are so many together and so many for each.
#[derive(Debug)]
pub struct Seats<K> {
    all: usize,
    of_one: usize,
    taken: Mutex<HashMap<K, usize>>,
}

/// A place, for as long as this is there.
#[derive(Debug)]
pub struct Seat<K: Eq + Hash + Clone> {
    seats: Arc<Seats<K>>,
    of: K,
}

impl<K: Eq + Hash + Clone> Seats<K> {
    pub fn new(all: usize, of_one: usize) -> Self {
        Self {
            all,
            of_one,
            taken: Mutex::default(),
        }
    }

    /// A place for `of`, unless there is none.
    pub fn take(self: &Arc<Self>, of: K) -> Option<Seat<K>> {
        let mut taken = self.taken.lock();
        let all: usize = taken.values().sum();
        let of_one = taken.get(&of).copied().unwrap_or(0);
        if all >= self.all || of_one >= self.of_one {
            return None;
        }
        taken.insert(of.clone(), of_one + 1);
        drop(taken);
        Some(Seat {
            seats: self.clone(),
            of,
        })
    }

    /// How many places are taken.
    pub fn taken(&self) -> usize {
        self.taken.lock().values().sum()
    }
}

impl<K: Eq + Hash + Clone> Seat<K> {
    /// Whose place it is.
    pub const fn of(&self) -> &K {
        &self.of
    }
}

impl<K: Eq + Hash + Clone> Drop for Seat<K> {
    fn drop(&mut self) {
        let mut taken = self.seats.taken.lock();
        match taken.get_mut(&self.of) {
            Some(count) if *count > 1 => *count -= 1,
            _ => {
                taken.remove(&self.of);
            }
        }
    }
}

/// What stands for the device at `address`: with IPv6 it has a whole network
/// of 64 bits for itself, and changes its address in there.
pub fn device(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => {
            let network = u128::from(address) >> 64 << 64;
            IpAddr::V6(Ipv6Addr::from(network))
        }
        address @ IpAddr::V4(_) => address,
    }
}

/// A connection that fails when the other side takes nothing for a while.
#[derive(Debug)]
pub struct Patient {
    stream: TcpStream,
    patience: Duration,
    /// Since when there is something the other side does not take, and how long
    /// that may go on.
    stuck: Option<Pin<Box<Sleep>>>,
}

impl Patient {
    /// Whoever does not answer for `silence` is gone: a phone that has left the
    /// Wi-Fi says nothing, and the system would take bytes for it for a long
    /// time.
    pub fn new(stream: TcpStream, patience: Duration, silence: Duration) -> Self {
        // Where the system cannot do that, it finds out later.
        let _ = SockRef::from(&stream).set_tcp_user_timeout(Some(silence));
        Self {
            stream,
            patience,
            stuck: None,
        }
    }
}

impl AsyncRead for Patient {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buffer)
    }
}

impl AsyncWrite for Patient {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        if let Poll::Ready(written) = Pin::new(&mut self.stream).poll_write(cx, bytes) {
            self.stuck = None;
            return Poll::Ready(written);
        }
        let patience = self.patience;
        let stuck = self.stuck.get_or_insert_with(|| Box::pin(sleep(patience)));
        ready!(stuck.as_mut().poll(cx));
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_places_for_each_and_for_all() {
        let seats = Arc::new(Seats::new(3, 2));
        let first = seats.take("a");
        let second = seats.take("a");
        assert!(first.is_some() && second.is_some());
        assert!(seats.take("a").is_none());
        let third = seats.take("b");
        assert!(third.is_some());
        assert!(seats.take("c").is_none());
        drop(first);
        assert_eq!(seats.taken(), 2);
        let again = seats.take("c");
        assert!(again.is_some());
        drop((second, third, again));
        assert_eq!(seats.taken(), 0);
        assert!(seats.taken.lock().is_empty());
    }

    /// The system counts from the first byte that is not confirmed, and that is a
    /// keepalive at the latest.
    #[tokio::test]
    async fn who_does_not_answer_is_not_waited_for() -> io::Result<()> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let _phone = TcpStream::connect(listener.local_addr()?).await?;
        let (stream, _) = listener.accept().await?;
        let silence = Duration::from_secs(45);
        let patient = Patient::new(stream, Duration::from_secs(15), silence);
        let set = SockRef::from(&patient.stream).tcp_user_timeout()?;
        assert_eq!(set, Some(silence));
        Ok(())
    }

    #[test]
    fn a_device_has_many_addresses() -> Result<(), std::net::AddrParseError> {
        assert_eq!(device("192.0.2.1".parse()?), "192.0.2.1".parse::<IpAddr>()?);
        assert_eq!(
            device("::ffff:192.0.2.1".parse()?),
            "192.0.2.1".parse::<IpAddr>()?
        );
        let one = device("2001:db8:1:2:3:4:5:6".parse()?);
        assert_eq!(one, device("2001:db8:1:2:9::1".parse()?));
        assert_ne!(one, device("2001:db8:1:3::1".parse()?));
        Ok(())
    }
}
