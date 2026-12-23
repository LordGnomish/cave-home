// SPDX-License-Identifier: Apache-2.0
//! The next connection of the listening socket, whatever errors come before it.
//!
//! Most errors of `accept` pass by themselves, and the Portal has to keep
//! running through them. Which ones do is what the home's own port and the
//! port for the devices go by as well (cave-home-binary, `src/accept.rs`;
//! cave-home-mqtt, `src/runtime/accept.rs`), after accept(2):
//!
//! | the error is about | the Portal |
//! |---|---|
//! | one connection, and is gone together with it | accepts again at once |
//! | the listening socket | ends with the error |
//! | anything else: no file descriptor, no buffer or no memory at the moment, a firewall rule, whatever is not known | accepts again after a pause, and says so in the log |

use crate::settings::Log;
use std::future::Future;
use std::io;
use std::time::Duration;
use tokio::time::{Instant, sleep};

/// The numbers of the errors on Linux (errno(3)), the system a hub runs on
/// (Charter §6.2); x86-64 and 64-bit ARM have the same.
mod errno {
    pub const EINTR: i32 = 4;
    pub const EBADF: i32 = 9;
    pub const EFAULT: i32 = 14;
    pub const EINVAL: i32 = 22;
    pub const ENONET: i32 = 64;
    pub const EPROTO: i32 = 71;
    pub const ENOTSOCK: i32 = 88;
    pub const ENOPROTOOPT: i32 = 92;
    pub const EOPNOTSUPP: i32 = 95;
    pub const ENETDOWN: i32 = 100;
    pub const ENETUNREACH: i32 = 101;
    pub const ECONNABORTED: i32 = 103;
    pub const ECONNRESET: i32 = 104;
    pub const ETIMEDOUT: i32 = 110;
    pub const EHOSTDOWN: i32 = 112;
    pub const EHOSTUNREACH: i32 = 113;
}

/// The pause after the first error that is waited out. Each further one is
/// twice as long as the one before, up to [`LONGEST_PAUSE`].
const FIRST_PAUSE: Duration = Duration::from_millis(10);
const LONGEST_PAUSE: Duration = Duration::from_secs(1);

/// How long no attempt may have failed for the next failure to be worth a line
/// in the log again. At its limit the hub has room for a connection in one
/// moment and none in the next.
const QUIET: Duration = Duration::from_secs(60);

/// What the log says then.
const NO_ROOM: &str = "nobody else can open the page of your home at the moment; your home keeps \
                       trying, and if this does not pass, restart your hub";

/// What the Portal does after an error of `accept`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    AtOnce,
    AfterAPause,
    End,
}

/// What the Portal does after `error`: the table at the top of this module.
///
/// An error without a number does not come from the system. Tokio returns
/// one when the runtime the listener belongs to is gone, and that does not
/// pass.
fn after(error: &io::Error) -> Next {
    use errno::{
        EBADF, ECONNABORTED, ECONNRESET, EFAULT, EHOSTDOWN, EHOSTUNREACH, EINTR, EINVAL, ENETDOWN,
        ENETUNREACH, ENONET, ENOPROTOOPT, ENOTSOCK, EOPNOTSUPP, EPROTO, ETIMEDOUT,
    };
    match error.raw_os_error() {
        None | Some(EBADF | EFAULT | EINVAL | ENOTSOCK | EOPNOTSUPP) => Next::End,
        Some(
            ECONNABORTED | EINTR | ENETDOWN | EPROTO | ENOPROTOOPT | EHOSTDOWN | ENONET
            | EHOSTUNREACH | ENETUNREACH | ECONNRESET | ETIMEDOUT,
        ) => Next::AtOnce,
        Some(_) => Next::AfterAPause,
    }
}

/// The connections that arrive at a listening socket, one after the other.
pub struct Arrivals {
    log: Log,
    /// When an attempt that was waited out failed last.
    failed: Option<Instant>,
}

impl Arrivals {
    pub const fn new(log: Log) -> Self {
        Self { log, failed: None }
    }

    /// The next connection. `accept` is that of the listener; it is called
    /// again after every error that passes. A caller may stop to wait at any
    /// time: no connection is lost then.
    ///
    /// # Errors
    /// The listening socket cannot be used.
    pub async fn next<C, A, F>(&mut self, mut accept: A) -> io::Result<C>
    where
        A: FnMut() -> F,
        F: Future<Output = io::Result<C>>,
    {
        let mut pause = FIRST_PAUSE;
        loop {
            let error = match accept().await {
                Ok(connection) => return Ok(connection),
                Err(error) => error,
            };
            match after(&error) {
                Next::AtOnce => {}
                Next::AfterAPause => {
                    let before = self.failed.replace(Instant::now());
                    if before.is_none_or(|failed| failed.elapsed() > QUIET) {
                        self.log.line(NO_ROOM);
                    }
                    sleep(pause).await;
                    pause = LONGEST_PAUSE.min(pause * 2);
                }
                Next::End => return Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! The clock is paused: it stands still while something can be done and
    //! then moves to the end of the next wait.

    use super::{Arrivals, NO_ROOM, Next, QUIET, after};
    use crate::settings::Log;
    use parking_lot::Mutex;
    use std::collections::VecDeque;
    use std::io;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::time::{Instant, advance};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// EMFILE: there is no file descriptor at the moment.
    const NO_DESCRIPTOR: i32 = 24;
    const CONNECTION_ABORTED: i32 = 103;
    const NOT_LISTENING: i32 = 22;

    #[test]
    fn what_passes_is_told_from_what_does_not() {
        let of_one_connection = [4, 64, 71, 92, 100, 101, 103, 104, 110, 112, 113];
        let of_the_listening_socket = [9, 14, 22, 88, 95];
        for number in 1..=133 {
            let error = io::Error::from_raw_os_error(number);
            let next = if of_one_connection.contains(&number) {
                Next::AtOnce
            } else if of_the_listening_socket.contains(&number) {
                Next::End
            } else {
                Next::AfterAPause
            };
            assert_eq!(after(&error), next, "{error}");
        }
        assert_eq!(after(&io::Error::other("the runtime is gone")), Next::End);
    }

    /// Take the next connection of a listener that fails with `errors` before
    /// there is one. Returns how long that took.
    async fn after_errors(arrivals: &mut Arrivals, errors: &[i32]) -> io::Result<Duration> {
        let begun = Instant::now();
        let mut errors: VecDeque<i32> = errors.iter().copied().collect();
        arrivals
            .next(|| {
                let error = errors.pop_front().map(io::Error::from_raw_os_error);
                std::future::ready(error.map_or(Ok(()), Err))
            })
            .await?;
        Ok(begun.elapsed())
    }

    fn listening() -> (Arrivals, Arc<Mutex<Vec<String>>>) {
        let said = Arc::new(Mutex::new(Vec::new()));
        let lines = said.clone();
        let log = Log::new(move |line| lines.lock().push(line.to_owned()));
        (Arrivals::new(log), said)
    }

    #[tokio::test(start_paused = true)]
    async fn the_pauses_grow_to_a_second_and_begin_short_again() -> TestResult {
        let (mut arrivals, _) = listening();
        let took = after_errors(&mut arrivals, &[NO_DESCRIPTOR; 9]).await?;
        let pauses = 10 + 20 + 40 + 80 + 160 + 320 + 640 + 1000 + 1000;
        assert_eq!(took, Duration::from_millis(pauses));
        let took = after_errors(&mut arrivals, &[NO_DESCRIPTOR]).await?;
        assert_eq!(took, Duration::from_millis(10));
        let took = after_errors(&mut arrivals, &[CONNECTION_ABORTED; 50]).await?;
        assert_eq!(took, Duration::ZERO);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_log_is_told_of_a_shortage_once() -> TestResult {
        let (mut arrivals, said) = listening();
        after_errors(&mut arrivals, &[CONNECTION_ABORTED]).await?;
        assert_eq!(*said.lock(), [""; 0]);
        after_errors(&mut arrivals, &[NO_DESCRIPTOR; 100]).await?;
        advance(QUIET / 2).await;
        after_errors(&mut arrivals, &[NO_DESCRIPTOR]).await?;
        assert_eq!(*said.lock(), [NO_ROOM]);
        advance(QUIET).await;
        after_errors(&mut arrivals, &[NO_DESCRIPTOR]).await?;
        assert_eq!(*said.lock(), [NO_ROOM, NO_ROOM]);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_error_of_the_listening_socket_is_returned() -> TestResult {
        let (mut arrivals, _) = listening();
        let ended = after_errors(&mut arrivals, &[NO_DESCRIPTOR, NOT_LISTENING]).await;
        let error = ended.err().ok_or("it went on")?;
        assert_eq!(error.raw_os_error(), Some(NOT_LISTENING));
        Ok(())
    }

    /// Charter §6.3, docs/ui-language.md: what a person notices and what they
    /// can do about it.
    #[test]
    fn the_log_uses_the_words_of_the_home() {
        assert!(NO_ROOM.contains("your home"));
        assert!(NO_ROOM.contains("restart your hub"));
        for word in ["accept", "client", "connection", "server", "socket"] {
            assert!(!NO_ROOM.contains(word), "{word}");
        }
    }
}
