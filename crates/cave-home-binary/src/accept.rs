// SPDX-License-Identifier: Apache-2.0
//! The connections that arrive at the home's own port ([`Arrivals`]).
//!
//! Most errors of `accept` pass by themselves, and a home has to keep running
//! through them. accept(2) says what each of them is about, and that decides
//! what the home does ([`after`]):
//!
//! | the error is about | errors | the home |
//! |---|---|---|
//! | one connection, and is gone together with it | ECONNABORTED; EINTR; the network errors of a new connection: ENETDOWN, EPROTO, ENOPROTOOPT, EHOSTDOWN, ENONET, EHOSTUNREACH, ENETUNREACH, ECONNRESET, ETIMEDOUT | accepts again at once |
//! | the listening socket | EBADF, EFAULT, EINVAL, ENOTSOCK, EOPNOTSUPP | stops with the error |
//! | something else: there is no file descriptor (EMFILE, ENFILE), no buffer or no memory (ENOBUFS, ENOMEM) at the moment, a firewall rule (EPERM), whatever is not known | accepts again after a pause, and says so in its log |
//!
//! What stops a home is a list, and what is not on it passes; it is that way
//! round because accept(2) leaves the list of what passes open. The listeners
//! for the household's devices do the same ([`cave_home_mqtt::runtime::Server`],
//! "What ends a listener"); they have no log.

use std::future::{Future, pending};
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, sleep, sleep_until};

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

/// How long no attempt may have failed before the log says that a shortage is
/// over.
///
/// At its limit a home has room for a connection in one moment and none in
/// the next. The log is told of that as of one shortage and not of every
/// connection.
const QUIET: Duration = Duration::from_secs(10);

/// What the log says when a shortage begins (Charter §6.3,
/// docs/ui-language.md).
const CANNOT: &str = "your home cannot take new connections at the moment and keeps trying; \
                      if this does not pass, restart your hub";

/// What the log says when it is over.
const CAN_AGAIN: &str = "your home can take new connections again";

/// What the home does after an error of `accept`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// It accepts again at once.
    AtOnce,
    /// It accepts again after a pause.
    AfterAPause,
    /// It stops with the error.
    End,
}

/// What the home does after `error`: the table at the top of this module.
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

/// A shortage the log has been told of.
struct Shortage {
    /// When an attempt failed last.
    last: Instant,
    /// Whether a connection has been taken since.
    taken: bool,
}

/// The connections that arrive at a port, one after the other
/// ([`Self::next`]), and what the log is told when one cannot be taken.
pub struct Arrivals<L> {
    log: L,
    /// Set from the line that says that there is a shortage to the line that
    /// says that it is over.
    shortage: Option<Shortage>,
}

impl<L: FnMut(&str)> Arrivals<L> {
    /// Nothing has arrived yet. `log` takes the lines for the log.
    pub const fn new(log: L) -> Self {
        Self {
            log,
            shortage: None,
        }
    }

    /// One of `places` for the next connection, or `None` as soon as `stop`
    /// resolves. It is free again when it is dropped. If all are taken, that is
    /// a shortage like any other.
    pub async fn place<S>(
        &mut self,
        places: &Arc<Semaphore>,
        stop: S,
    ) -> Option<OwnedSemaphorePermit>
    where
        S: Future<Output = ()>,
    {
        if let Ok(place) = places.clone().try_acquire_owned() {
            return Some(place);
        }
        self.there_is_no_room();
        let place = tokio::select! {
            biased;
            () = stop => return None,
            place = places.clone().acquire_owned() => place,
        };
        // It has lasted up to now.
        self.there_is_no_room();
        place.ok()
    }

    /// Nobody else can be taken at the moment. The log is told, unless it
    /// knows.
    fn there_is_no_room(&mut self) {
        if self.shortage.is_none() {
            (self.log)(CANNOT);
        }
        self.shortage = Some(Shortage {
            last: Instant::now(),
            taken: false,
        });
    }

    /// The next connection, or `None` as soon as `stop` resolves, in the
    /// middle of a pause as well. `accept` is the `accept` of the listener;
    /// it is called again after every error that passes.
    ///
    /// The pauses begin short with every call, that is, after every
    /// connection. Connections that arrive during a pause wait at the system,
    /// in the queue of the listening socket (listen(2)).
    ///
    /// # Errors
    /// The error that says that the listening socket cannot be used
    /// ([`Next::End`]).
    pub async fn next<C, A, F, S>(&mut self, accept: A, stop: S) -> io::Result<Option<C>>
    where
        A: FnMut() -> F,
        F: Future<Output = io::Result<C>>,
        S: Future<Output = ()>,
    {
        tokio::select! {
            biased;
            () = stop => Ok(None),
            connection = self.accept_until_one(accept) => connection.map(Some),
        }
    }

    /// Call `accept` until there is a connection or an error that does not
    /// pass.
    async fn accept_until_one<C, A, F>(&mut self, mut accept: A) -> io::Result<C>
    where
        A: FnMut() -> F,
        F: Future<Output = io::Result<C>>,
    {
        let mut pause = FIRST_PAUSE;
        loop {
            let accepted = tokio::select! {
                biased;
                () = end_of(self.shortage.as_ref()) => {
                    self.shortage = None;
                    (self.log)(CAN_AGAIN);
                    continue;
                }
                accepted = accept() => accepted,
            };
            let error = match accepted {
                Ok(connection) => {
                    if let Some(shortage) = &mut self.shortage {
                        shortage.taken = true;
                    }
                    return Ok(connection);
                }
                Err(error) => error,
            };
            match after(&error) {
                Next::AtOnce => {}
                Next::AfterAPause => {
                    self.there_is_no_room();
                    sleep(pause).await;
                    pause = LONGEST_PAUSE.min(pause * 2);
                }
                Next::End => return Err(error),
            }
        }
    }
}

/// Wait until `shortage` is over: a connection has been taken, and for
/// [`QUIET`] no attempt has failed. Without a shortage nothing ends.
async fn end_of(shortage: Option<&Shortage>) {
    match shortage {
        Some(Shortage { last, taken: true }) => sleep_until(*last + QUIET).await,
        _ => pending().await,
    }
}

#[cfg(test)]
mod tests {
    //! The clock of the tests about time is paused: it stands still while
    //! something can be done and then moves to the end of the next wait, so
    //! that what it shows is what was waited for, to the millisecond.

    use super::{Arrivals, CAN_AGAIN, CANNOT, Next, after};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::fs::File;
    use std::future::{Future, pending};
    use std::io;
    use std::net::{TcpListener, TcpStream, UdpSocket};
    use std::os::fd::OwnedFd;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::runtime::Runtime;
    use tokio::sync::Semaphore;
    use tokio::time::{Instant, sleep, sleep_until};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    // ---- which error is which -----------------------------------------------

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

    const NO_ROOM: i32 = 24;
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
    fn after_an_error_of_one_connection_the_home_goes_on_at_once() {
        expect_after(&OF_ONE_CONNECTION, Next::AtOnce);
    }

    #[test]
    fn an_error_of_the_moment_is_waited_out() {
        expect_after(&OF_THE_MOMENT, Next::AfterAPause);
    }

    #[test]
    fn an_error_of_the_listening_socket_is_the_end() {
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
    fn what_the_system_says_of_something_that_does_not_listen_is_the_end() -> TestResult {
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
    fn a_listener_without_its_runtime_is_the_end() -> TestResult {
        let gone = Runtime::new()?;
        let listener = gone.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))?;
        drop(gone);
        let accepted = Runtime::new()?.block_on(listener.accept());
        let error = accepted.err().ok_or("a connection was accepted")?;
        assert_eq!(error.raw_os_error(), None, "{error}");
        assert_eq!(after(&error), Next::End, "{error}");
        Ok(())
    }

    // ---- the next connection ------------------------------------------------

    /// A listener whose `accept` returns what the test says, and then waits
    /// for a connection that does not come.
    #[derive(Default)]
    struct Script {
        results: RefCell<VecDeque<io::Result<u8>>>,
        /// When `accept` was called.
        calls: RefCell<Vec<Instant>>,
    }

    impl Script {
        /// Next come `errors`, each the number of an error of the system.
        fn fails(&self, errors: impl IntoIterator<Item = i32>) -> &Self {
            let errors = errors
                .into_iter()
                .map(|number| Err(io::Error::from_raw_os_error(number)));
            self.results.borrow_mut().extend(errors);
            self
        }

        /// Next comes a connection.
        fn accepts(&self, connection: u8) -> &Self {
            self.results.borrow_mut().push_back(Ok(connection));
            self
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
    async fn errors_of_connections_take_no_time_and_are_not_worth_a_line() -> TestResult {
        let script = Script::default();
        let errors = OF_ONE_CONNECTION.map(|(number, _)| number);
        script.fails(errors).accepts(7);
        let said = RefCell::new(Vec::new());
        let mut arrivals = Arrivals::new(|line: &str| said.borrow_mut().push(line.to_owned()));
        let begun = Instant::now();
        let connection = arrivals.next(|| script.accept(), pending()).await?;
        assert_eq!(connection, Some(7));
        assert_eq!(begun.elapsed(), Duration::ZERO);
        assert_eq!(*said.borrow(), [""; 0]);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_pause_grows_to_a_second_and_is_short_again_after_a_connection() -> TestResult {
        let script = Script::default();
        let mut arrivals = Arrivals::new(|_: &str| {});
        script.fails([NO_ROOM; 10]).accepts(1);
        let connection = arrivals.next(|| script.accept(), pending()).await?;
        assert_eq!(connection, Some(1));
        assert_eq!(
            script.pauses(),
            [10, 20, 40, 80, 160, 320, 640, 1000, 1000, 1000]
        );

        // An error of one connection in between changes nothing.
        script
            .fails([NO_ROOM, CONNECTION_ABORTED, NO_ROOM])
            .accepts(2);
        let connection = arrivals.next(|| script.accept(), pending()).await?;
        assert_eq!(connection, Some(2));
        assert_eq!(script.pauses(), [10, 0, 20]);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_is_noticed_at_once_in_the_middle_of_a_pause() -> TestResult {
        let script = Script::default();
        script.fails([NO_ROOM; 100]);
        let mut arrivals = Arrivals::new(|_: &str| {});
        let begun = Instant::now();
        // The eighth pause lasts from 1.27 to 2.27 seconds.
        let stop = sleep(Duration::from_millis(1500));
        let connection = arrivals.next(|| script.accept(), stop).await?;
        assert_eq!(connection, None);
        assert_eq!(begun.elapsed(), Duration::from_millis(1500));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_error_of_the_listening_socket_is_returned() -> TestResult {
        let script = Script::default();
        script.fails([NO_ROOM, CONNECTION_ABORTED, NOT_LISTENING]);
        let mut arrivals = Arrivals::new(|_: &str| {});
        let ended = arrivals.next(|| script.accept(), pending()).await;
        let error = ended.err().ok_or("the home went on")?;
        assert_eq!(error.raw_os_error(), Some(NOT_LISTENING));
        Ok(())
    }

    // ---- what the log is told -----------------------------------------------

    /// At its limit a home has room for a connection in one moment and none
    /// in the next. That is one shortage.
    #[tokio::test(start_paused = true)]
    async fn the_log_is_told_of_a_shortage_once_and_of_its_end_once() -> TestResult {
        let begun = Instant::now();
        let said = RefCell::new(Vec::new());
        let mut arrivals = Arrivals::new(|line: &str| {
            let moment = begun.elapsed().as_millis();
            said.borrow_mut().push((moment, line.to_owned()));
        });
        let script = Script::default();
        // Attempts at 0, 10 and 30 ms fail, the one at 70 ms does not; the
        // last one that fails is that at 90 ms.
        script.fails([NO_ROOM; 3]).accepts(1);
        script.fails([NO_ROOM]).accepts(2);
        script.fails([NO_ROOM; 2]).accepts(3).accepts(4);

        let mut taken = Vec::new();
        let an_hour = begun + Duration::from_secs(3600);
        while let Some(connection) = arrivals
            .next(|| script.accept(), sleep_until(an_hour))
            .await?
        {
            taken.push(connection);
        }
        assert_eq!(taken, [1, 2, 3, 4]);
        // Ten seconds in which nothing failed end it.
        let expected = [(0, CANNOT.to_owned()), (10_090, CAN_AGAIN.to_owned())];
        assert_eq!(*said.borrow(), expected);

        // The next shortage is another one.
        said.borrow_mut().clear();
        script.fails([NO_ROOM]).accepts(5);
        let two_hours = begun + Duration::from_secs(7200);
        while let Some(connection) = arrivals
            .next(|| script.accept(), sleep_until(two_hours))
            .await?
        {
            taken.push(connection);
        }
        assert_eq!(taken, [1, 2, 3, 4, 5]);
        let expected = [
            (3_600_000, CANNOT.to_owned()),
            (3_610_000, CAN_AGAIN.to_owned()),
        ];
        assert_eq!(*said.borrow(), expected);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_log_is_not_told_of_an_end_before_a_connection_has_been_taken() -> TestResult {
        let said = RefCell::new(Vec::new());
        let mut arrivals = Arrivals::new(|line: &str| said.borrow_mut().push(line.to_owned()));
        let script = Script::default();
        script.fails([NO_ROOM]);
        let an_hour = sleep(Duration::from_secs(3600));
        let connection = arrivals.next(|| script.accept(), an_hour).await?;
        assert_eq!(connection, None);
        assert_eq!(*said.borrow(), [CANNOT]);

        script.accepts(1);
        let connection = arrivals.next(|| script.accept(), pending()).await?;
        assert_eq!(connection, Some(1));
        let a_moment = sleep(Duration::from_millis(1));
        let connection = arrivals.next(|| script.accept(), a_moment).await?;
        assert_eq!(connection, None);
        assert_eq!(*said.borrow(), [CANNOT, CAN_AGAIN]);
        Ok(())
    }

    /// It ends when somebody has left and somebody else has come, ten seconds
    /// after there was no place last.
    #[tokio::test(start_paused = true)]
    async fn when_all_places_are_taken_that_is_a_shortage() -> TestResult {
        let begun = Instant::now();
        let said = RefCell::new(Vec::new());
        let mut arrivals = Arrivals::new(|line: &str| {
            let moment = begun.elapsed().as_secs();
            said.borrow_mut().push((moment, line.to_owned()));
        });
        let places = Arc::new(Semaphore::new(2));
        let script = Script::default();
        script.accepts(1).accepts(2);
        let first = arrivals.place(&places, pending()).await;
        let second = arrivals.place(&places, pending()).await.ok_or("no place")?;
        assert_eq!(*said.borrow(), []);

        // Nobody leaves for a minute.
        let leaves = async {
            sleep(Duration::from_secs(60)).await;
            drop(second);
        };
        let (third, ()) = tokio::join!(arrivals.place(&places, pending()), leaves);
        third.as_ref().ok_or("no place")?;
        assert_eq!(begun.elapsed(), Duration::from_secs(60));
        let connection = arrivals.next(|| script.accept(), pending()).await?;
        assert_eq!(connection, Some(1));
        assert_eq!(*said.borrow(), [(0, CANNOT.to_owned())]);

        drop(first);
        let fourth = arrivals.place(&places, pending()).await;
        fourth.as_ref().ok_or("no place")?;
        let ten_minutes = || sleep(Duration::from_secs(600));
        while arrivals
            .next(|| script.accept(), ten_minutes())
            .await?
            .is_some()
        {}
        let expected = [(0, CANNOT.to_owned()), (70, CAN_AGAIN.to_owned())];
        assert_eq!(*said.borrow(), expected);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_is_noticed_at_once_while_all_places_are_taken() {
        let mut arrivals = Arrivals::new(|_: &str| {});
        let places = Arc::new(Semaphore::new(0));
        let begun = Instant::now();
        let stop = sleep(Duration::from_secs(7));
        assert!(arrivals.place(&places, stop).await.is_none());
        assert_eq!(begun.elapsed(), Duration::from_secs(7));
    }

    /// Charter §6.3, docs/ui-language.md: what is wrong and what a person can
    /// do about it, in the words of the home.
    #[test]
    fn the_log_uses_the_words_of_the_home() {
        for line in [CANNOT, CAN_AGAIN] {
            let lower = line.to_ascii_lowercase();
            assert!(lower.contains("your home"), "{line}");
            for word in [
                "accept",
                "apiserver",
                "client",
                "descriptor",
                "errno",
                "file",
                "limit",
                "memory",
                "socket",
                "tcp",
            ] {
                assert!(!lower.contains(word), "`{word}` in: {line}");
            }
        }
        assert!(CANNOT.contains("restart"), "{CANNOT}");
    }
}
