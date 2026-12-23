//! What a listener does after an error of `accept`.
//!
//! Most of these errors pass by themselves, and a home has to keep running
//! through them. accept(2) says what each of them is about, and that decides
//! what the listener does ([`after`]):
//!
//! | the error is about | errors | the listener |
//! |---|---|---|
//! | one connection, and is gone together with it | ECONNABORTED; EINTR; the "already-pending network errors on the new socket": ENETDOWN, EPROTO, ENOPROTOOPT, EHOSTDOWN, ENONET, EHOSTUNREACH, ENETUNREACH, and those TCP itself has for a connection, ECONNRESET and ETIMEDOUT | accepts again at once |
//! | the listening socket | EBADF, EFAULT, EINVAL, ENOTSOCK, EOPNOTSUPP | ends with the error |
//! | something else: there is no file descriptor (EMFILE, ENFILE), no buffer or no memory (ENOBUFS, ENOMEM) at the moment, a firewall rule (EPERM), whatever is not known | accepts again after a pause |
//!
//! The list that has to be complete is that of the errors that end a
//! listener; what is not on it passes. It is that way round because
//! accept(2) leaves the other list open ("Various Linux kernels can return
//! other errors"), and because the two possible mistakes differ in weight:
//! an error that is wrongly taken to pass costs an attempt a second, one
//! that is wrongly taken to be the end costs a home its listener. What is
//! not known to belong to one connection is waited out, so that an error
//! that stays does not keep the listener busy.
//!
//! EOPNOTSUPP is on accept(2)'s list of network errors as well. A socket
//! that is no stream socket returns it every time, so it ends the listener.

use std::future::Future;
use std::io;
use std::time::Duration;
use tokio::time::sleep;

/// The numbers of the errors on Linux (errno(3)), the system a hub runs on
/// (Charter §6.2); x86-64 and 64-bit ARM have the same. The standard library
/// has an [`io::ErrorKind`] for some of them, and none for EBADF or ENOTSOCK.
mod errno {
    pub(super) const EINTR: i32 = 4;
    pub(super) const EBADF: i32 = 9;
    pub(super) const EFAULT: i32 = 14;
    pub(super) const EINVAL: i32 = 22;
    pub(super) const ENONET: i32 = 64;
    pub(super) const EPROTO: i32 = 71;
    pub(super) const ENOTSOCK: i32 = 88;
    pub(super) const ENOPROTOOPT: i32 = 92;
    pub(super) const EOPNOTSUPP: i32 = 95;
    pub(super) const ENETDOWN: i32 = 100;
    pub(super) const ENETUNREACH: i32 = 101;
    pub(super) const ECONNABORTED: i32 = 103;
    pub(super) const ECONNRESET: i32 = 104;
    pub(super) const ETIMEDOUT: i32 = 110;
    pub(super) const EHOSTDOWN: i32 = 112;
    pub(super) const EHOSTUNREACH: i32 = 113;
}

/// The pause after the first error that is waited out. Each further one is
/// twice as long as the one before, up to [`LONGEST_PAUSE`].
const FIRST_PAUSE: Duration = Duration::from_millis(10);

/// The longest pause between two attempts.
const LONGEST_PAUSE: Duration = Duration::from_secs(1);

/// What a listener does after an error of `accept`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// It accepts again at once.
    AtOnce,
    /// It accepts again after a pause.
    AfterAPause,
    /// It ends with the error.
    End,
}

/// What a listener does after `error`: the table at the top of this module.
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

/// The next connection of a listener, or `None` as soon as `stop` resolves,
/// in the middle of a pause as well. `accept` is the `accept` of the
/// listener; it is called again after every error that passes.
///
/// The pauses begin short with every call, that is, after every connection.
/// Connections that arrive during a pause wait at the system, in the queue
/// of the listening socket (listen(2)).
///
/// # Errors
/// The error that ends the listener ([`Next::End`]).
pub(super) async fn next_connection<C, A, F, S>(accept: A, stop: S) -> io::Result<Option<C>>
where
    A: FnMut() -> F,
    F: Future<Output = io::Result<C>>,
    S: Future<Output = ()>,
{
    tokio::select! {
        biased;
        () = stop => Ok(None),
        connection = accept_until_one(accept) => connection.map(Some),
    }
}

/// Call `accept` until there is a connection or an error that ends the
/// listener.
async fn accept_until_one<C, A, F>(mut accept: A) -> io::Result<C>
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
                sleep(pause).await;
                pause = LONGEST_PAUSE.min(pause * 2);
            }
            Next::End => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    //! The clock of the tests about time is paused: it stands still while
    //! something can be done and then moves to the end of the next wait, so
    //! that what it shows is what was waited for, to the millisecond.

    use super::{Next, after, next_connection};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::fs::File;
    use std::future::{Future, pending};
    use std::io;
    use std::net::{TcpListener, TcpStream, UdpSocket};
    use std::os::fd::OwnedFd;
    use std::time::Duration;
    use tokio::runtime::Runtime;
    use tokio::time::{Instant, sleep};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The errors accept(2) ties to one connection, and the words the system
    /// has for each: a connection that was aborted, a call that was
    /// interrupted before there was one, and the network errors of a new
    /// TCP/IP connection.
    const OF_ONE_CONNECTION: [(i32, &str); 11] = [
        (4, "Interrupted system call"),            // EINTR
        (64, "Machine is not on the network"),     // ENONET
        (71, "Protocol error"),                    // EPROTO
        (92, "Protocol not available"),            // ENOPROTOOPT
        (100, "Network is down"),                  // ENETDOWN
        (101, "Network is unreachable"),           // ENETUNREACH
        (103, "Software caused connection abort"), // ECONNABORTED
        (104, "Connection reset by peer"),         // ECONNRESET
        (110, "Connection timed out"),             // ETIMEDOUT
        (112, "Host is down"),                     // EHOSTDOWN
        (113, "No route to host"),                 // EHOSTUNREACH
    ];

    /// The errors that say that there is no file descriptor, no buffer or no
    /// memory at the moment.
    const OF_THE_MOMENT: [(i32, &str); 4] = [
        (12, "Cannot allocate memory"),        // ENOMEM
        (23, "Too many open files in system"), // ENFILE
        (24, "Too many open files"),           // EMFILE
        (105, "No buffer space available"),    // ENOBUFS
    ];

    /// The errors that say that the listening socket cannot be used.
    const OF_THE_LISTENING_SOCKET: [(i32, &str); 5] = [
        (9, "Bad file descriptor"),             // EBADF
        (14, "Bad address"),                    // EFAULT
        (22, "Invalid argument"),               // EINVAL
        (88, "Socket operation on non-socket"), // ENOTSOCK
        (95, "Operation not supported"),        // EOPNOTSUPP
    ];

    const NO_FILE_DESCRIPTOR: i32 = 24;
    const CONNECTION_ABORTED: i32 = 103;
    const NOT_LISTENING: i32 = 22;

    /// Every error of `errors` must be followed by `next`.
    fn expect_after(errors: &[(i32, &str)], next: Next) {
        for (number, words) in errors {
            let error = io::Error::from_raw_os_error(*number);
            // The number is the one that is meant. The words are those of the
            // GNU C library.
            if cfg!(target_env = "gnu") {
                assert!(error.to_string().starts_with(words), "{number}: {error}");
            }
            assert_eq!(after(&error), next, "{error}");
        }
    }

    #[test]
    fn after_an_error_of_one_connection_the_listener_goes_on_at_once() {
        expect_after(&OF_ONE_CONNECTION, Next::AtOnce);
    }

    #[test]
    fn an_error_of_the_moment_is_waited_out() {
        expect_after(&OF_THE_MOMENT, Next::AfterAPause);
    }

    #[test]
    fn an_error_of_the_listening_socket_ends_the_listener() {
        expect_after(&OF_THE_LISTENING_SOCKET, Next::End);
    }

    #[test]
    fn every_other_error_of_the_system_is_waited_out() {
        let known: Vec<i32> = OF_ONE_CONNECTION
            .iter()
            .chain(&OF_THE_LISTENING_SOCKET)
            .map(|(number, _)| *number)
            .collect();
        for number in (1..=133).filter(|number| !known.contains(number)) {
            let error = io::Error::from_raw_os_error(number);
            assert_eq!(after(&error), Next::AfterAPause, "{error}");
        }
    }

    #[test]
    fn what_the_system_says_of_something_that_does_not_listen_ends_the_listener() -> TestResult {
        let listening = TcpListener::bind("127.0.0.1:0")?;
        let not_listening = [
            OwnedFd::from(File::open("/dev/null")?),
            OwnedFd::from(UdpSocket::bind("127.0.0.1:0")?),
            OwnedFd::from(TcpStream::connect(listening.local_addr()?)?),
        ];
        for socket in not_listening {
            let accepted = TcpListener::from(socket).accept();
            let error = accepted.err().ok_or("a connection was accepted")?;
            assert_eq!(after(&error), Next::End, "{error}");
        }
        Ok(())
    }

    /// Tokio's own error, not one of the system: the listener belongs to a
    /// runtime that is no more.
    #[test]
    fn a_listener_without_its_runtime_ends() -> TestResult {
        let gone = Runtime::new()?;
        let listener = gone.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))?;
        drop(gone);
        let accepted = Runtime::new()?.block_on(listener.accept());
        let error = accepted.err().ok_or("a connection was accepted")?;
        assert_eq!(error.raw_os_error(), None, "{error}");
        assert_eq!(after(&error), Next::End, "{error}");
        Ok(())
    }

    /// A listener whose `accept` returns what the test says, and then waits
    /// for a connection that does not come.
    struct Script {
        results: RefCell<VecDeque<io::Result<u8>>>,
        /// When `accept` was called.
        calls: RefCell<Vec<Instant>>,
    }

    impl Script {
        /// Each number is an error of the system; a connection follows.
        fn new(errors: impl IntoIterator<Item = i32>, connection: u8) -> Self {
            let script = Self {
                results: RefCell::default(),
                calls: RefCell::default(),
            };
            script.then(errors, connection);
            script
        }

        fn then(&self, errors: impl IntoIterator<Item = i32>, connection: u8) {
            let errors = errors
                .into_iter()
                .map(|number| Err(io::Error::from_raw_os_error(number)));
            let mut results = self.results.borrow_mut();
            results.extend(errors);
            results.push_back(Ok(connection));
        }

        fn accept(&self) -> impl Future<Output = io::Result<u8>> {
            self.calls.borrow_mut().push(Instant::now());
            let result = self.results.borrow_mut().pop_front();
            async {
                match result {
                    Some(result) => result,
                    None => pending().await,
                }
            }
        }

        /// The time between one call of `accept` and the next, since this
        /// was asked last.
        fn pauses(&self) -> Vec<u128> {
            let calls = self.calls.take();
            let pairs = calls.iter().zip(calls.iter().skip(1));
            pairs
                .map(|(call, next)| next.duration_since(*call).as_millis())
                .collect()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_waited_for_after_errors_of_connections() -> TestResult {
        let errors = OF_ONE_CONNECTION.map(|(number, _)| number);
        let listener = Script::new(errors, 7);
        let begun = Instant::now();
        let connection = next_connection(|| listener.accept(), pending()).await?;
        assert_eq!(connection, Some(7));
        assert_eq!(begun.elapsed(), Duration::ZERO);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_pause_grows_to_a_second_and_is_short_again_after_a_connection() -> TestResult {
        let listener = Script::new([NO_FILE_DESCRIPTOR; 10], 1);
        let connection = next_connection(|| listener.accept(), pending()).await?;
        assert_eq!(connection, Some(1));
        assert_eq!(
            listener.pauses(),
            [10, 20, 40, 80, 160, 320, 640, 1000, 1000, 1000]
        );

        // An error of one connection in between changes nothing.
        let errors = [NO_FILE_DESCRIPTOR, CONNECTION_ABORTED, NO_FILE_DESCRIPTOR];
        listener.then(errors, 2);
        let connection = next_connection(|| listener.accept(), pending()).await?;
        assert_eq!(connection, Some(2));
        assert_eq!(listener.pauses(), [10, 0, 20]);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_is_noticed_at_once_in_the_middle_of_a_pause() -> TestResult {
        let listener = Script::new([NO_FILE_DESCRIPTOR; 100], 1);
        let begun = Instant::now();
        // The eighth pause lasts from 1.27 to 2.27 seconds.
        let stop = sleep(Duration::from_millis(1500));
        let connection = next_connection(|| listener.accept(), stop).await?;
        assert_eq!(connection, None);
        assert_eq!(begun.elapsed(), Duration::from_millis(1500));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_is_noticed_while_no_connection_comes_and_before_one_that_waits() -> TestResult {
        let listener = Script::new([], 1);
        let stopped = next_connection(|| listener.accept(), async {}).await?;
        assert_eq!(stopped, None);
        assert_eq!(listener.pauses(), [0_u128; 0]);

        let connection = next_connection(|| listener.accept(), pending()).await?;
        assert_eq!(connection, Some(1));
        let stop = sleep(Duration::from_secs(3600));
        let stopped = next_connection(|| listener.accept(), stop).await?;
        assert_eq!(stopped, None);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_error_of_the_listening_socket_is_returned() -> TestResult {
        let errors = [NO_FILE_DESCRIPTOR, CONNECTION_ABORTED, NOT_LISTENING];
        let listener = Script::new(errors, 1);
        let ended = next_connection(|| listener.accept(), pending()).await;
        let error = ended.err().ok_or("the listener went on")?;
        assert_eq!(error.raw_os_error(), Some(NOT_LISTENING));
        Ok(())
    }
}
