// SPDX-License-Identifier: Apache-2.0
//! The home's own port: where programs on this computer, `cavehomectl` and
//! `kubectl` among them, ask for what [`crate::apirest`] has. It is for them and
//! for nothing else ([`who`]), and none of them can keep the others from it
//! ([`limits`]).

mod answer;
mod connection;
mod guests;
mod limits;
mod patience;
mod watch;
mod who;

use self::guests::Guests;
use self::limits::{CONNECTIONS, TIME_FOR_AN_ANSWER, TIME_OF_SILENCE, TIME_TO_FINISH, WATCHES};
use self::who::Names;
use crate::accept::Arrivals;
use crate::log::log_line;
use crate::network::name_of_this_computer;
use crate::server::{SharedRegistry, TlsListener};
use socket2::{SockRef, TcpKeepalive};
use std::io;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch as flag};
use tokio::task::JoinSet;
use tokio::time::timeout;

/// What every connection needs.
struct Port {
    registry: SharedRegistry,
    names: Names,
    /// What encrypts the connections, if they are.
    tls: Option<TlsListener>,
    /// The places for watches.
    watches: Arc<Semaphore>,
    /// Flips when the port closes.
    closing: flag::Receiver<bool>,
}

/// Take what arrives at `listener` until `shutdown` flips, or until the
/// listening socket cannot be used, which is an error. It goes on after every
/// other error of `accept` ([`crate::accept`]), and the log says once when
/// there is no room for another connection and once when there is again.
///
/// Then nobody else gets in, answers that are on their way have
/// [`TIME_TO_FINISH`], and nobody else is waited for. When this returns every
/// connection is closed.
///
/// With `tls` every connection is encrypted, and whoever has no certificate is
/// turned away if one is asked for. `chosen` is what a person has opened the
/// port on, an address or a name.
pub async fn serve(
    listener: TcpListener,
    registry: SharedRegistry,
    shutdown: flag::Receiver<bool>,
    tls: Option<TlsListener>,
    chosen: &str,
) -> io::Result<()> {
    let address = listener.local_addr()?.ip();
    let (close, closing) = flag::channel(false);
    let port = Arc::new(Port {
        registry,
        names: Names::new(chosen, address, name_of_this_computer),
        tls,
        watches: Arc::new(Semaphore::new(WATCHES)),
        closing,
    });
    let places = Arc::new(Semaphore::new(CONNECTIONS));
    let guests = Guests::at(address);
    let mut arrivals = Arrivals::new(log_line);
    let mut connections = JoinSet::new();
    let ended = loop {
        while connections.try_join_next().is_some() {}
        let Some(place) = arrivals.place(&places, flips(&shutdown)).await else {
            break Ok(());
        };
        let arrival = arrivals.next(|| listener.accept(), flips(&shutdown)).await;
        let (stream, from) = match arrival {
            Ok(Some(arrival)) => arrival,
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        };
        // Without an address nobody is there any more.
        let (Some(guest), Ok(address)) = (guests.welcome(from.ip()), stream.local_addr()) else {
            continue;
        };
        // An error says the same.
        let _ = end_with_the_other_side(&stream);
        let port = port.clone();
        connections.spawn(async move {
            port.talk_to(stream, address).await;
            drop((guest, place));
        });
    };
    drop(listener);
    let _ = close.send(true);
    let finished = async { while connections.join_next().await.is_some() {} };
    if timeout(TIME_TO_FINISH, finished).await.is_err() {
        connections.shutdown().await;
    }
    ended
}

/// Wait until `flag` flips, or nobody is left who could flip it.
async fn flips(flag: &flag::Receiver<bool>) {
    let _ = flag.clone().wait_for(|flag| *flag).await;
}

/// Whether `flag` has flipped, or nobody is left who could flip it.
fn has_flipped(flag: &flag::Receiver<bool>) -> bool {
    *flag.borrow() || flag.has_changed().is_err()
}

/// Have the system end `stream` when the other side is gone without a word: it
/// asks after [`TIME_OF_SILENCE`], and does not wait longer than
/// [`TIME_FOR_AN_ANSWER`] for a sign of life, nor for a sign that something has
/// arrived (tcp(7)).
fn end_with_the_other_side(stream: &TcpStream) -> io::Result<()> {
    // An event is small, and nothing is to wait for a second one.
    stream.set_nodelay(true)?;
    let asks = TcpKeepalive::new()
        .with_time(TIME_OF_SILENCE)
        .with_interval(TIME_FOR_AN_ANSWER);
    let socket = SockRef::from(stream);
    socket.set_tcp_keepalive(&asks)?;
    socket.set_tcp_user_timeout(Some(TIME_FOR_AN_ANSWER))
}

#[cfg(test)]
mod tests {
    use super::end_with_the_other_side;
    use super::limits::{TIME_FOR_AN_ANSWER, TIME_OF_SILENCE};
    use socket2::SockRef;
    use tokio::net::{TcpListener, TcpStream};

    /// That the system keeps to it takes a network that loses everything.
    #[tokio::test]
    async fn the_system_is_told_to_ask_whether_somebody_is_still_there()
    -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let _other = TcpStream::connect(listener.local_addr()?).await?;
        let (stream, _) = listener.accept().await?;
        end_with_the_other_side(&stream)?;
        let socket = SockRef::from(&stream);
        assert!(socket.keepalive()?);
        assert_eq!(socket.tcp_keepalive_time()?, TIME_OF_SILENCE);
        assert_eq!(socket.tcp_keepalive_interval()?, TIME_FOR_AN_ANSWER);
        assert_eq!(socket.tcp_user_timeout()?, Some(TIME_FOR_AN_ANSWER));
        assert!(stream.nodelay()?);
        Ok(())
    }
}
