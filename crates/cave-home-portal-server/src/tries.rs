// SPDX-License-Identifier: Apache-2.0
//! How fast names and passwords can be tried.
//!
//! Nobody is ever refused for having been wrong too often: that would let one
//! person keep the others out. After some wrong tries the next ones are only
//! looked at more slowly, one after the other:
//!
//! - The tries of one address wait for each other. After five wrong ones there
//!   is a pause before the next, up to ten seconds
//!   ([`TRIES_OF_ONE_ADDRESS`]).
//! - The tries of all addresses wait for each other as well, in the order in
//!   which they come. After twenty wrong ones two are looked at in a second
//!   ([`TRIES_OF_ALL`]).
//!
//! An address has one try among those of all. So whoever wants to get in waits
//! half a second for every other address that is trying at the same moment, and
//! a right password is right at the end of it. Those who are signed in have
//! nothing to do with any of this.

use crate::limits::{
    Pace, REMEMBERED_ADDRESSES, TRIES_OF_ALL, TRIES_OF_ONE_ADDRESS, WRONG_TRIES_COUNT_FOR,
};
use crate::settings::Log;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{Instant, sleep_until};

/// How long the log says nothing more about one address.
const BETWEEN_LINES_ABOUT_ONE: Duration = Duration::from_secs(10 * 60);

/// How long it says nothing more about any address.
const BETWEEN_LINES: Duration = Duration::from_secs(60);

/// Tries that are looked at one after the other. The lock is given to those who
/// wait for it in the order in which they came.
type Line = tokio::sync::Mutex<Past>;

/// What there has been in a [`Line`].
#[derive(Default)]
struct Past {
    /// The wrong tries that count.
    wrong: u32,
    /// When the last one was.
    last: Option<Instant>,
    /// Wrong tries the log has not been told of.
    unsaid: u32,
    /// When the log was told of this address.
    said: Option<Instant>,
}

impl Past {
    /// Whether nothing of it counts any more.
    fn is_over(&self, now: Instant) -> bool {
        self.last
            .is_none_or(|last| now.saturating_duration_since(last) >= WRONG_TRIES_COUNT_FOR)
    }

    /// When the next try can be looked at.
    fn next(&self, pace: &Pace) -> Option<Instant> {
        let pauses = self.wrong.checked_sub(pace.free)?;
        // From the tenth on it is the longest one anyway.
        let pause = pace.first_pause * 2_u32.pow(pauses.min(10));
        Some(self.last? + pause.min(pace.longest_pause))
    }

    /// Wait until the next try can be looked at.
    async fn turn(&mut self, pace: &Pace) {
        if self.is_over(Instant::now()) {
            self.wrong = 0;
        }
        if let Some(next) = self.next(pace) {
            sleep_until(next).await;
        }
    }

    const fn was_wrong(&mut self, now: Instant) {
        self.wrong = self.wrong.saturating_add(1);
        self.last = Some(now);
    }
}

/// The names and passwords that are tried in one home.
pub struct Tries {
    log: Log,
    of_one: Mutex<HashMap<IpAddr, Arc<Line>>>,
    of_all: Line,
    /// When the log was told of any address.
    said: Mutex<Option<Instant>>,
}

impl Tries {
    pub fn new(log: Log) -> Self {
        Self {
            log,
            of_one: Mutex::default(),
            of_all: Line::default(),
            said: Mutex::default(),
        }
    }

    /// Look at a try from `address` when it has its turn, and return whether it
    /// `is_right`. Whoever does not wait for that has not tried.
    pub async fn look_at(&self, address: IpAddr, is_right: impl FnOnce() -> bool + Send) -> bool {
        let address = address.to_canonical();
        let line = self.line_of(address);
        let mut of_one = line.lock().await;
        of_one.turn(&TRIES_OF_ONE_ADDRESS).await;
        let mut of_all = self.of_all.lock().await;
        of_all.turn(&TRIES_OF_ALL).await;
        let is_right = is_right();
        let now = Instant::now();
        if !is_right {
            of_all.was_wrong(now);
        }
        drop(of_all);
        if is_right {
            *of_one = Past::default();
        } else {
            of_one.was_wrong(now);
            self.say(address, &mut of_one, now);
        }
        drop(of_one);
        is_right
    }

    /// The tries of `address`.
    fn line_of(&self, address: IpAddr) -> Arc<Line> {
        let mut lines = self.of_one.lock();
        if lines.len() >= REMEMBERED_ADDRESSES && !lines.contains_key(&address) {
            // Whoever tried longest ago is forgotten. Where the line is taken,
            // somebody waits or is looked at.
            let last = |(address, line): (&IpAddr, &Arc<Line>)| {
                Some((line.try_lock().ok()?.last, *address))
            };
            let oldest = lines.iter().filter_map(last).min();
            if let Some((_, address)) = oldest {
                lines.remove(&address);
            }
        }
        lines.entry(address).or_default().clone()
    }

    /// Tell the log, unless it has been told of this address or of any a short
    /// while ago.
    fn say(&self, address: IpAddr, past: &mut Past, now: Instant) {
        past.unsaid += 1;
        let is_quiet = |said: Option<Instant>, pause| {
            said.is_none_or(|said| now.saturating_duration_since(said) >= pause)
        };
        let mut said = self.said.lock();
        if !is_quiet(past.said, BETWEEN_LINES_ABOUT_ONE) || !is_quiet(*said, BETWEEN_LINES) {
            return;
        }
        *said = Some(now);
        drop(said);
        past.said = Some(now);
        let times = match std::mem::take(&mut past.unsaid) {
            1 => String::new(),
            times => format!(" ({times} times)"),
        };
        self.log.line(&format!(
            "somebody at {address} could not sign in to your home: the name or the password was \
             wrong{times}"
        ));
    }
}

#[cfg(test)]
mod tests {
    //! The clock is paused: it stands still while something can be done and
    //! then moves to the end of the next wait, so that what it shows is what
    //! was waited for.

    use super::{BETWEEN_LINES, BETWEEN_LINES_ABOUT_ONE, Tries};
    use crate::limits::{REMEMBERED_ADDRESSES, WRONG_TRIES_COUNT_FOR};
    use crate::settings::Log;
    use parking_lot::Mutex;
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tokio::task::JoinSet;
    use tokio::time::{Instant, advance, timeout};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const fn computer(number: u16) -> IpAddr {
        let [high, low] = number.to_be_bytes();
        IpAddr::V4(Ipv4Addr::new(192, 0, high, low))
    }

    fn quiet() -> Tries {
        Tries::new(Log::new(|_| {}))
    }

    /// Have `address` try once and return how long it waited, in milliseconds.
    async fn waited(tries: &Tries, address: IpAddr, is_right: bool) -> u128 {
        let begun = Instant::now();
        assert_eq!(tries.look_at(address, || is_right).await, is_right);
        begun.elapsed().as_millis()
    }

    #[tokio::test(start_paused = true)]
    async fn after_five_wrong_tries_the_pauses_grow_to_ten_seconds() {
        let tries = quiet();
        let mut pauses = Vec::new();
        for _ in 0..12 {
            pauses.push(waited(&tries, computer(1), false).await);
        }
        let expected = [0, 0, 0, 0, 0, 1, 2, 4, 8, 10, 10, 10];
        assert_eq!(pauses, expected.map(|seconds| seconds * 1000));
    }

    /// The pause runs from the last try, so whoever takes their time to type
    /// notices nothing of it.
    #[tokio::test(start_paused = true)]
    async fn typing_counts_as_waiting() {
        let tries = quiet();
        for _ in 0..8 {
            waited(&tries, computer(1), false).await;
        }
        advance(Duration::from_millis(7999)).await;
        assert_eq!(waited(&tries, computer(1), false).await, 1);
        advance(Duration::from_secs(10)).await;
        assert_eq!(waited(&tries, computer(1), false).await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn the_right_password_is_right_after_any_number_of_wrong_ones() {
        let tries = quiet();
        for _ in 0..100 {
            waited(&tries, computer(1), false).await;
        }
        assert_eq!(waited(&tries, computer(1), true).await, 10_000);
        // From here on the address begins anew.
        assert_eq!(waited(&tries, computer(1), false).await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn one_address_does_not_slow_down_another() {
        let tries = quiet();
        for _ in 0..12 {
            waited(&tries, computer(1), false).await;
        }
        assert_eq!(waited(&tries, computer(2), false).await, 0);
        assert_eq!(waited(&tries, computer(2), true).await, 0);
        // The same one, as an IPv6 socket shows it.
        let IpAddr::V4(address) = computer(1) else {
            return;
        };
        let same = IpAddr::V6(address.to_ipv6_mapped());
        assert_eq!(waited(&tries, same, false).await, 10_000);
    }

    #[tokio::test(start_paused = true)]
    async fn all_addresses_together_try_twice_a_second() {
        let tries = quiet();
        for number in 0..20 {
            assert_eq!(waited(&tries, computer(number), false).await, 0);
        }
        for number in 20..60 {
            assert_eq!(waited(&tries, computer(number), false).await, 500);
        }
        assert_eq!(waited(&tries, computer(60), true).await, 500);
    }

    /// Somebody tries as often as the hub lets them, on every connection one
    /// address can have, and somebody else wants to get in.
    #[tokio::test(start_paused = true)]
    async fn nobody_waits_longer_than_a_moment_for_somebody_else() {
        let tries = Arc::new(quiet());
        for _ in 0..30 {
            waited(&tries, computer(1), false).await;
        }
        let mut busy = JoinSet::new();
        for _ in 0..64 {
            let tries = tries.clone();
            busy.spawn(async move { waited(&tries, computer(1), false).await });
        }
        for _ in 0..20 {
            tokio::task::yield_now().await;
            advance(Duration::from_millis(3700)).await;
            assert!(waited(&tries, computer(2), true).await <= 1000);
        }
        assert!(busy.try_join_next().is_some(), "they had their turns too");
    }

    /// Those who wait have their turn in the order in which they came.
    #[tokio::test(start_paused = true)]
    async fn nobody_is_overtaken() {
        let tries = Arc::new(quiet());
        for number in 0..20 {
            waited(&tries, computer(number), false).await;
        }
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut waiting = JoinSet::new();
        for number in 100..110 {
            let (tries, order) = (tries.clone(), order.clone());
            waiting.spawn(async move {
                waited(&tries, computer(number), false).await;
                order.lock().push(number);
            });
            tokio::task::yield_now().await;
        }
        let begun = Instant::now();
        while waiting.join_next().await.is_some() {}
        assert_eq!(*order.lock(), (100..110).collect::<Vec<_>>());
        assert_eq!(begun.elapsed(), Duration::from_secs(5));
    }

    #[tokio::test(start_paused = true)]
    async fn whoever_does_not_wait_has_not_tried_and_holds_up_nobody() {
        let tries = quiet();
        for _ in 0..12 {
            waited(&tries, computer(1), false).await;
        }
        let is_looked_at = AtomicBool::new(false);
        let gives_up = tries.look_at(computer(1), || {
            is_looked_at.store(true, Ordering::Relaxed);
            true
        });
        assert!(timeout(Duration::from_secs(4), gives_up).await.is_err());
        assert!(!is_looked_at.load(Ordering::Relaxed));
        assert_eq!(waited(&tries, computer(1), false).await, 6000);
    }

    #[tokio::test(start_paused = true)]
    async fn wrong_tries_are_forgotten_after_a_quarter_of_an_hour() {
        let tries = quiet();
        for _ in 0..12 {
            waited(&tries, computer(1), false).await;
        }
        for number in 2..40 {
            waited(&tries, computer(number), false).await;
        }
        advance(WRONG_TRIES_COUNT_FOR).await;
        for _ in 0..5 {
            assert_eq!(waited(&tries, computer(1), false).await, 0);
        }
        assert_eq!(waited(&tries, computer(1), false).await, 1000);
    }

    #[tokio::test(start_paused = true)]
    async fn only_so_many_addresses_are_remembered() {
        let tries = quiet();
        let many = u16::try_from(REMEMBERED_ADDRESSES).unwrap_or(u16::MAX);
        for _ in 0..7 {
            waited(&tries, computer(0), false).await;
        }
        for number in 1..=2 * many {
            waited(&tries, computer(number), false).await;
        }
        assert_eq!(tries.of_one.lock().len(), REMEMBERED_ADDRESSES);
        assert!(!tries.of_one.lock().contains_key(&computer(0)));
        // The last one is remembered, and so is everybody who waits.
        assert!(tries.of_one.lock().contains_key(&computer(2 * many)));
    }

    #[tokio::test(start_paused = true)]
    async fn the_log_has_a_line_now_and_then() -> TestResult {
        let said = Arc::new(Mutex::new(Vec::new()));
        let lines = said.clone();
        let tries = Tries::new(Log::new(move |line| lines.lock().push(line.to_owned())));
        let wrong = async |number: u16| {
            tries.look_at(computer(number), || false).await;
            std::mem::take(&mut *said.lock())
        };
        let line = wrong(7).await.pop().ok_or("nothing was said")?;
        assert_eq!(
            line,
            "somebody at 192.0.0.7 could not sign in to your home: the name or the password was \
             wrong"
        );
        assert_eq!(wrong(7).await, [""; 0]);
        assert_eq!(wrong(8).await, [""; 0], "another one a moment later");
        advance(BETWEEN_LINES).await;
        assert_eq!(wrong(7).await, [""; 0], "it has been said of this one");
        let line = wrong(8).await.pop().ok_or("nothing was said")?;
        assert!(line.contains("192.0.0.8"), "{line}");
        assert!(line.ends_with("wrong (2 times)"), "{line}");
        advance(BETWEEN_LINES_ABOUT_ONE).await;
        let line = wrong(7).await.pop().ok_or("nothing was said")?;
        assert!(line.ends_with("wrong (3 times)"), "{line}");

        for word in ["token", "session", "client", "credential", "login"] {
            assert!(!line.contains(word), "{line}");
        }
        Ok(())
    }
}
