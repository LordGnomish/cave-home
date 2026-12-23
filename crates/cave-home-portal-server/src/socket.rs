// SPDX-License-Identifier: Apache-2.0
//! What the system between the hub and a browser is told about a connection.
//!
//! [`crate::patience`] ends a connection when the browser does not take an
//! answer in time, and [`crate::streams`] keeps the news for a page that is
//! slow. Neither notices anything while the system takes whatever it is given.
//! Without these settings it does so for hundreds of KB, and it goes on for a
//! quarter of an hour with a phone that has left the house (tcp(7)).

use crate::limits::TIME_FOR_AN_ANSWER;
use socket2::SockRef;
use tokio::net::TcpStream;

/// How much the system takes that it has not sent yet, in bytes. That is
/// about eighteen tiles, or a tenth of a second of a slow Wi-Fi.
const UNSENT: u32 = 16 * 1024;

/// Tell the system how the Portal wants to have `stream`. Without one of these
/// settings the connection works as well, so an error makes no difference.
pub fn set_up(stream: &TcpStream) {
    let socket = SockRef::from(stream);
    // An event is small, and nothing is to wait for a second one.
    let _ = socket.set_tcp_nodelay(true);
    // Linux, which a hub runs on (Charter §6.2), has the other two.
    #[cfg(target_os = "linux")]
    {
        // For a browser that acknowledges nothing any more.
        let _ = socket.set_tcp_user_timeout(Some(TIME_FOR_AN_ANSWER));
        let _ = socket.set_tcp_notsent_lowat(UNSENT);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{UNSENT, set_up};
    use crate::limits::TIME_FOR_AN_ANSWER;
    use crate::testing::TestResult;
    use socket2::SockRef;
    use tokio::net::{TcpListener, TcpStream};

    #[tokio::test]
    async fn the_system_does_as_it_was_told() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let _browser = TcpStream::connect(listener.local_addr()?).await?;
        let (stream, _) = listener.accept().await?;
        set_up(&stream);
        let socket = SockRef::from(&stream);
        assert!(socket.tcp_nodelay()?);
        assert_eq!(socket.tcp_user_timeout()?, Some(TIME_FOR_AN_ANSWER));
        assert_eq!(socket.tcp_notsent_lowat()?, UNSENT);
        Ok(())
    }
}
