// SPDX-License-Identifier: Apache-2.0
//! The home's own port: where programs on this computer, `cavehomectl` and
//! `kubectl` among them, ask for what [`crate::apirest`] has. It is for them and
//! for nothing else ([`who`]), and none of them can keep the others from it
//! ([`limits`]).

mod answer;
mod connection;
mod crowd;
mod guests;
mod limits;
mod patience;
mod watch;
mod who;

use self::crowd::{Caller, Crowd, Present};
use self::guests::Guests;
use self::limits::{
    ANSWERS, BODIES, CONNECTIONS, TIME_FOR_A_HEAD, TIME_FOR_AN_ANSWER, TIME_OF_SILENCE,
    TIME_TO_FINISH, WATCHES,
};
use self::who::Names;
use crate::accept::Arrivals;
use crate::log::log_line;
use crate::network::name_of_this_computer;
use crate::server::{SharedRegistry, TlsListener};
use socket2::{SockRef, TcpKeepalive};
use std::future::poll_fn;
use std::io;
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::Interest;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch as flag};
use tokio::task::{JoinSet, unconstrained};
use tokio::time::{sleep, timeout};

/// What every connection needs.
struct Port {
    registry: SharedRegistry,
    names: Names,
    /// What encrypts the connections, if they are.
    tls: Option<TlsListener>,
    /// The places for watches.
    watches: Guests,
    /// The bytes of large objects on their way to the home.
    bodies: Guests,
    /// The bytes of large answers that nobody has read yet.
    answers: Guests,
    /// Flips when the port closes.
    closing: flag::Receiver<bool>,
}

/// Take what arrives at `listener` until `shutdown` flips, or until the
/// listening socket cannot be used, which is an error. It goes on after every
/// other error of `accept` ([`crate::accept`]), and the log says once when
/// there is no room for another connection and once when there is again. While
/// there is none, whoever the home only waits for makes way ([`crowd`]).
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
        watches: Guests::of(WATCHES, address),
        bodies: Guests::of(BODIES, address),
        answers: Guests::of(ANSWERS, address),
        closing,
    });
    let places = Arc::new(Semaphore::new(CONNECTIONS));
    let guests = Guests::at(address);
    let crowd = Crowd::default();
    // Whether somebody has made way a short time ago.
    let is_crowded = AtomicBool::new(false);
    // Whether those who arrive have waited in the queue of the system.
    let mut have_waited = false;
    let mut arrivals = Arrivals::new(log_line);
    let mut connections = JoinSet::new();
    let ended = loop {
        while connections.try_join_next().is_some() {}
        let free = places.available_permits();
        let Some(place) = tokio::select!(
            biased;
            place = arrivals.place(&places, flips(&shutdown)) => place,
            never = crowd.makes_way(&is_crowded) => match never {},
        ) else {
            break Ok(());
        };
        if free >= CONNECTIONS / 2 {
            is_crowded.store(false, Ordering::Relaxed);
        }
        have_waited |= free == 0;
        let nobody_waits = AtomicBool::new(false);
        let accept = || accept(&listener, &nobody_waits);
        let arrival = arrivals.next(accept, flips(&shutdown)).await;
        have_waited &= !nobody_waits.into_inner();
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
        let present = crowd.joined_by(Caller::new(from.ip()));
        connections.spawn(async move {
            port.welcome(stream, address, &present, have_waited).await;
            drop((present, guest, place));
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

impl Port {
    /// Talk to somebody until they are done, or have to make way. If they
    /// `have_waited` for that in the queue of the system, they may have given up
    /// in the meantime.
    async fn welcome(
        &self,
        stream: TcpStream,
        address: SocketAddr,
        present: &Present,
        have_waited: bool,
    ) {
        let caller = &*present.caller;
        let talks = async {
            if have_waited {
                let Some(has_left) = self.has_left(&stream).await else {
                    return;
                };
                caller.has_left.store(has_left, Ordering::Relaxed);
            }
            self.talk_to(stream, address, caller).await;
        };
        tokio::select! {
            biased;
            () = talks => {}
            () = caller.has_to_go() => {}
        }
    }

    /// Whether the other side of `stream` was done with sending before the home
    /// has read anything, `None` if nothing comes from there.
    ///
    /// That is what the system knows of a program that has given up and closed
    /// its connection. One that still listens looks the same (tcp(7) has no word
    /// for it), so it is told that nothing was done and can send it again. Of a
    /// computer that is gone without a word nobody knows anything.
    async fn has_left(&self, stream: &TcpStream) -> Option<bool> {
        let looks = async {
            if stream.peek(&mut [0]).await? == 0 {
                return Ok(true);
            }
            // The runtime takes for granted that a new connection can be read. It
            // hears from the system how it is before the end of any pause.
            sleep(Duration::from_millis(1)).await;
            let ready = stream.ready(Interest::READABLE).await?;
            Ok::<_, io::Error>(ready.is_read_closed())
        };
        tokio::select! {
            biased;
            () = flips(&self.closing) => None,
            has_left = timeout(TIME_FOR_A_HEAD, looks) => has_left.ok()?.ok(),
        }
    }
}

/// The next connection. `nobody_waits` is set if there was none yet.
async fn accept(
    listener: &TcpListener,
    nobody_waits: &AtomicBool,
) -> io::Result<(TcpStream, SocketAddr)> {
    // Else the runtime could say that there is none, only to give others a turn.
    let mut accepted = pin!(unconstrained(listener.accept()));
    poll_fn(|context| {
        let accepted = accepted.as_mut().poll(context);
        if accepted.is_pending() {
            nobody_waits.store(true, Ordering::Relaxed);
        }
        accepted
    })
    .await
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
/// [`TIME_FOR_AN_ANSWER`] for a sign of life, nor, on Linux, for a sign that
/// something has arrived (tcp(7)). Other systems, where people work on the home,
/// have a time of their own for that.
fn end_with_the_other_side(stream: &TcpStream) -> io::Result<()> {
    // An event is small, and nothing is to wait for a second one.
    stream.set_nodelay(true)?;
    let asks = TcpKeepalive::new()
        .with_time(TIME_OF_SILENCE)
        .with_interval(TIME_FOR_AN_ANSWER);
    let socket = SockRef::from(stream);
    socket.set_tcp_keepalive(&asks)?;
    #[cfg(target_os = "linux")]
    socket.set_tcp_user_timeout(Some(TIME_FOR_AN_ANSWER))?;
    Ok(())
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
        #[cfg(target_os = "linux")]
        assert_eq!(socket.tcp_user_timeout()?, Some(TIME_FOR_AN_ANSWER));
        assert!(stream.nodelay()?);
        Ok(())
    }
}
