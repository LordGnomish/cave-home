// SPDX-License-Identifier: Apache-2.0
//! What the system is told about the connection of a client.
//!
//! What the writer of a connection has written is the system's, and nobody can
//! take it back. By itself the system takes megabytes for a client that does not
//! read, and tries for a quarter of an hour to get them to one that does not
//! answer (tcp(7), `tcp_wmem`, `tcp_retries2`). A device that is back within that
//! time hears all of it, however old it is: "unlock" as well.

use socket2::SockRef;
use std::time::Duration;
use tokio::net::TcpStream;

/// How much the system takes that it has not sent yet, in bytes: 16 KiB, which are
/// about fifty messages of a lamp. The rest waits in the queue of the connection,
/// where it is left out when it is [too late](super::outbox).
#[cfg(target_os = "linux")]
const UNSENT: u32 = 16 * 1024;

/// Tell the system how the server wants to have `stream`
/// ([`Server::with_delivery_timeout`](super::Server::with_delivery_timeout)). The
/// connection works without it as well, so an error makes no difference.
pub(super) fn set_up(stream: &TcpStream, delivery_timeout: Duration) {
    let socket = SockRef::from(stream);
    // A message is small, and nothing is to wait for a second one.
    let _ = socket.set_tcp_nodelay(true);
    // Linux, which a hub runs on (Charter §6.2), has the other two.
    #[cfg(target_os = "linux")]
    {
        // It takes 0 for no limit.
        let limit = delivery_timeout.max(Duration::from_millis(1));
        let _ = socket.set_tcp_user_timeout(Some(limit));
        let _ = socket.set_tcp_notsent_lowat(UNSENT);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = delivery_timeout;
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{UNSENT, set_up};
    use socket2::SockRef;
    use std::time::Duration;
    use tokio::net::{TcpListener, TcpStream};

    /// That the system keeps to it is in `tests/runtime_stalled`.
    #[tokio::test]
    async fn the_system_does_as_it_was_told() -> std::io::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let _lamp = TcpStream::connect(listener.local_addr()?).await?;
        let (stream, _) = listener.accept().await?;
        for (told, set) in [
            (Duration::from_secs(20), Duration::from_secs(20)),
            (Duration::ZERO, Duration::from_millis(1)),
        ] {
            set_up(&stream, told);
            let socket = SockRef::from(&stream);
            assert!(socket.tcp_nodelay()?);
            assert_eq!(socket.tcp_user_timeout()?, Some(set));
            assert_eq!(socket.tcp_notsent_lowat()?, UNSENT);
        }
        Ok(())
    }
}
