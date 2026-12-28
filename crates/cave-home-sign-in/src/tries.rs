// SPDX-License-Identifier: Apache-2.0
//! How fast passwords can be tried.
//!
//! Nobody is ever refused for having been wrong too often: that would let one
//! person keep the others out. After some wrong tries the next ones are only
//! looked at more slowly, one after the other:
//!
//! - The tries of one address wait for each other. After five wrong ones there
//!   is a pause before each, up to ten seconds ([`Rule::of_one_address`]).
//! - On the page the tries of all addresses wait for each other as well, in the
//!   order in which they come. After twenty wrong ones two are looked at in a second
//!   ([`Rule::of_all`]).
//!
//! An address has one try among those of all. So whoever wants to get in waits
//! half a second for every other address that is trying at the same moment, and
//! ten seconds for every try of the same address that is in front. A right
//! password is right at the end of it.
//!
//! Who waits has a connection, and there are not many of them. So only
//! [so many](Rule::waiting_of_one_address) wait for one address, and
//! [so many](Rule::waiting) altogether. One more is not looked at and does not count:
//! its browser is told at once to try again in a moment.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::OwnedMutexGuard;
use tokio::time::{Instant, sleep_until};

/// How often a wrong password is looked at.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// So many wrong tries make nobody wait.
    pub free: u32,
    /// The pause after the next one. Each further one is twice as long.
    pub first_pause: Duration,
    /// The longest pause.
    pub longest_pause: Duration,
}

/// How fast passwords can be tried at one door of the home.
#[derive(Debug, Clone, Copy)]
pub struct Rule {
    /// The tries that come from one address. They add up for those who share an
    /// address, because its tries are looked at one after the other.
    pub of_one_address: Pace,
    /// The tries of all addresses together. `None` where no address waits for
    /// another one.
    pub of_all: Option<Pace>,
    /// The tries of one address that wait to be looked at. One more is told at
    /// once to try again in a moment.
    ///
    /// Without a pace of all together nobody waits at an address that has not
    /// been wrong, and so many can come from there at once as there are.
    pub waiting_of_one_address: usize,
    /// The tries that wait altogether. While half of these places are taken an
    /// address has no second one, so that it takes many addresses, and not only
    /// some, before somebody new has to try again later.
    pub waiting: usize,
}

impl Rule {
    /// The page of the home.
    ///
    /// Five tries are for a person who has to look twice. The pauses after that
    /// are shorter than typing it once more, up to ten seconds.
    ///
    /// All addresses together have two tries a second, however many computers
    /// take part. That is what makes the password of the family long enough. It
    /// is not slower because everybody who signs in then waits for the others,
    /// half a second for each address that is trying too.
    ///
    /// A right password waits for forty seconds at most behind the wrong ones of
    /// somebody who shares the address. A browser waits longer than that, and the
    /// other connections of the address are free for those who are signed in.
    pub const PEOPLE: Self = Self {
        of_one_address: Pace {
            free: 5,
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(10),
        },
        of_all: Some(Pace {
            free: 20,
            first_pause: Duration::from_millis(500),
            longest_pause: Duration::from_millis(500),
        }),
        waiting_of_one_address: 4,
        waiting: 32,
    };

    /// The door for the devices.
    ///
    /// One address waits as on the page. All together do not: after a power cut
    /// every device of the home comes at the same moment, and none is to wait
    /// because of another one. Their password is twice as long as that of the
    /// family, so that this makes no difference.
    ///
    /// Sixteen of an address can wait, because all devices behind a bridge or a proxy
    /// have the same one. A device takes a connection while it waits, and all that wait
    /// are a quarter of those from one address.
    pub const DEVICES: Self = Self {
        of_all: None,
        waiting_of_one_address: 16,
        waiting: 64,
        ..Self::PEOPLE
    };
}

const _: () = {
    let people = Rule::PEOPLE;
    if let Some(of_all) = people.of_all {
        assert!(people.of_one_address.free < of_all.free);
    }
    assert!(people.waiting_of_one_address < people.waiting / 2);
};

/// After this long without a wrong try the ones before are forgotten.
pub const WRONG_TRIES_COUNT_FOR: Duration = Duration::from_secs(15 * 60);

/// The addresses whose wrong tries are remembered. For one more the one is
/// forgotten that tried longest ago; the pace of all together stays.
const REMEMBERED_ADDRESSES: usize = 256;

/// How long the log says nothing more about one address.
const BETWEEN_LINES_ABOUT_ONE: Duration = Duration::from_secs(10 * 60);

/// How long it says nothing more about any address.
const BETWEEN_LINES: Duration = Duration::from_secs(60);

/// What has become of a try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tried {
    Right,
    Wrong,
    /// The same, and the next one of this address has to wait.
    WrongAgain,
    /// Too many others are waiting. Nobody has looked at it.
    NotNow,
}

/// Tries that are looked at one after the other. The lock is given to those who
/// wait for it in the order in which they came.
type Turns = tokio::sync::Mutex<Past>;

/// What there has been in the [`Turns`] so far.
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

    /// Whether the next try has to wait.
    fn is_slow(&self, pace: &Pace) -> bool {
        !self.is_over(Instant::now()) && self.next(pace).is_some()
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

/// The addresses that have tried, and who waits.
#[derive(Default)]
struct Lines {
    of_one: HashMap<IpAddr, Line>,
    /// How many tries have one of the places there are for all.
    waiting: usize,
}

/// The tries of one address.
#[derive(Default)]
struct Line {
    /// How many of them have one of the places.
    waiting: usize,
    /// How many there are, with a place or without.
    here: usize,
    /// Up to when the next one has to wait, if nobody is right before.
    slow_until: Option<Instant>,
    turns: Arc<Turns>,
}

/// The place of a try that waits, up to the moment when it has been looked at.
/// It is free again when this is dropped.
struct Place<'a> {
    lines: &'a Mutex<Lines>,
    address: IpAddr,
    /// Whether it is one of those that there are only so many of.
    is_one_of_few: bool,
    turns: Arc<Turns>,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut lines = self.lines.lock();
        let place = usize::from(self.is_one_of_few);
        lines.waiting -= place;
        // Nobody forgets an address while a try of it waits.
        if let Some(line) = lines.of_one.get_mut(&self.address) {
            line.waiting -= place;
            line.here -= 1;
        }
    }
}

/// Who is told that an address was wrong, and how often since it was told last.
type Say = dyn Fn(IpAddr, u32) + Send + Sync;

/// The passwords that are tried at one door of the home.
pub struct Tries {
    rule: Rule,
    say: Box<Say>,
    lines: Mutex<Lines>,
    of_all: Turns,
    /// When the log was told of any address.
    said: Mutex<Option<Instant>>,
}

impl Tries {
    /// `say` is for the log. It hears of an address every ten minutes at most, and
    /// of any address once a minute at most.
    #[must_use]
    pub fn new(rule: Rule, say: impl Fn(IpAddr, u32) + Send + Sync + 'static) -> Self {
        Self {
            rule,
            say: Box::new(say),
            lines: Mutex::default(),
            of_all: Turns::default(),
            said: Mutex::default(),
        }
    }

    /// Look at a try from `address` when it has its turn, and return whether it
    /// `is_right`, or at once that there are too many. Whoever does not wait
    /// for that has not tried, if the hub notices.
    pub async fn look_at(&self, address: IpAddr, is_right: impl FnOnce() -> bool + Send) -> Tried {
        let address = address.to_canonical();
        let Some((place, mut of_one)) = self.first_in_line(address).await else {
            return Tried::NotNow;
        };
        let rule = &self.rule.of_one_address;
        of_one.turn(rule).await;
        let is_right = self.looked_at(is_right).await;
        let now = Instant::now();
        let tried = if is_right {
            *of_one = Past::default();
            self.is_slow_until(address, None);
            Tried::Right
        } else {
            of_one.was_wrong(now);
            self.say(address, &mut of_one, now);
            if of_one.next(rule).is_some() {
                self.is_slow_until(address, Some(now + WRONG_TRIES_COUNT_FOR));
                Tried::WrongAgain
            } else {
                Tried::Wrong
            }
        };
        drop(of_one);
        drop(place);
        tried
    }

    /// Wait until nobody of `address` is in front any more. `None` if too many wait
    /// already.
    async fn first_in_line(&self, address: IpAddr) -> Option<(Place<'_>, OwnedMutexGuard<Past>)> {
        loop {
            let place = self.place(address)?;
            let of_one = place.turns.clone().lock_owned().await;
            if place.is_one_of_few || !of_one.is_slow(&self.rule.of_one_address) {
                return Some((place, of_one));
            }
            // Others who came at the same moment were wrong, so this one needs one
            // of the few places from now on.
        }
    }

    /// Look at a try that has the turn of its address, when it has that of all.
    async fn looked_at(&self, is_right: impl FnOnce() -> bool + Send) -> bool {
        let Some(pace) = &self.rule.of_all else {
            return is_right();
        };
        let mut of_all = self.of_all.lock().await;
        of_all.turn(pace).await;
        let is_right = is_right();
        if !is_right {
            of_all.was_wrong(Instant::now());
        }
        is_right
    }

    fn is_slow_until(&self, address: IpAddr, until: Option<Instant>) {
        if let Some(line) = self.lines.lock().of_one.get_mut(&address) {
            line.slow_until = until;
        }
    }

    /// A place for a try of `address`, `None` if too many wait already.
    ///
    /// The second half of the places is for addresses that have none yet. So
    /// some that try again and again do not keep out all others.
    fn place(&self, address: IpAddr) -> Option<Place<'_>> {
        let now = Instant::now();
        let mut lines = self.lines.lock();
        let of_this = lines.of_one.get(&address);
        let is_slow = of_this.and_then(|line| line.slow_until);
        let is_one_of_few = self.rule.of_all.is_some() || is_slow.is_some_and(|until| now < until);
        let is_new = of_this.is_none();
        let most = match of_this.map_or(0, |line| line.waiting) {
            0 => self.rule.waiting,
            waiting if waiting < self.rule.waiting_of_one_address => self.rule.waiting / 2,
            _ => 0,
        };
        if is_one_of_few && lines.waiting >= most {
            return None;
        }
        if is_new && lines.of_one.len() >= REMEMBERED_ADDRESSES {
            // Whoever tried longest ago is forgotten, but nobody who waits.
            let last = |(address, line): (&IpAddr, &Line)| {
                let last = line.turns.try_lock().ok()?.last;
                (line.here == 0).then_some((last, *address))
            };
            let oldest = lines.of_one.iter().filter_map(last).min();
            if let Some((_, address)) = oldest {
                lines.of_one.remove(&address);
            }
        }
        let place = usize::from(is_one_of_few);
        lines.waiting += place;
        let line = lines.of_one.entry(address).or_default();
        line.waiting += place;
        line.here += 1;
        let turns = line.turns.clone();
        drop(lines);
        Some(Place {
            lines: &self.lines,
            address,
            is_one_of_few,
            turns,
        })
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
        let times = std::mem::take(&mut past.unsaid);
        (self.say)(address, times);
    }
}

#[cfg(test)]
mod tests {
    //! The clock is paused: it stands still while something can be done and
    //! then moves to the end of the next wait, so that what it shows is what
    //! was waited for.

    use super::{
        BETWEEN_LINES, BETWEEN_LINES_ABOUT_ONE, REMEMBERED_ADDRESSES, Rule, Tried, Tries,
        WRONG_TRIES_COUNT_FOR,
    };
    use parking_lot::Mutex;
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tokio::task::JoinSet;
    use tokio::time::{Instant, advance, sleep, timeout};

    const WAITING_TRIES: usize = Rule::PEOPLE.waiting;
    const WAITING_TRIES_OF_ONE_ADDRESS: usize = Rule::PEOPLE.waiting_of_one_address;

    const fn computer(number: u16) -> IpAddr {
        let [high, low] = number.to_be_bytes();
        IpAddr::V4(Ipv4Addr::new(192, 0, high, low))
    }

    fn quiet() -> Tries {
        Tries::new(Rule::PEOPLE, |_, _| {})
    }

    /// Have `address` try once and return how long it waited, in milliseconds.
    async fn waited(tries: &Tries, address: IpAddr, is_right: bool) -> u128 {
        let begun = Instant::now();
        let outcome = tries.look_at(address, || is_right).await;
        assert_ne!(outcome, Tried::NotNow);
        assert_eq!(outcome == Tried::Right, is_right);
        begun.elapsed().as_millis()
    }

    /// Have `address` try a wrong password without an end, on a task of its
    /// own for each of `count` connections.
    fn keep_trying(tries: &Arc<Tries>, address: IpAddr, count: usize) -> JoinSet<()> {
        let mut busy = JoinSet::new();
        for _ in 0..count {
            let tries = tries.clone();
            busy.spawn(async move {
                loop {
                    if tries.look_at(address, || false).await == Tried::NotNow {
                        sleep(Duration::from_millis(10)).await;
                    }
                }
            });
        }
        busy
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

    /// So the page can say it before somebody waits.
    #[tokio::test(start_paused = true)]
    async fn a_wrong_try_says_whether_the_next_one_has_to_wait() {
        let tries = quiet();
        let is = |address, is_right| tries.look_at(computer(address), move || is_right);
        for _ in 0..4 {
            assert_eq!(is(1, false).await, Tried::Wrong);
        }
        for _ in 0..3 {
            assert_eq!(is(1, false).await, Tried::WrongAgain);
            assert_eq!(is(2, true).await, Tried::Right);
        }
        assert_eq!(is(2, false).await, Tried::Wrong);
        // A right one is the end of it.
        assert_eq!(is(1, true).await, Tried::Right);
        assert_eq!(is(1, false).await, Tried::Wrong);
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
        // From here on the address begins anew. What all of them have tried
        // still counts.
        for _ in 0..5 {
            assert!(waited(&tries, computer(1), false).await <= 500);
        }
        assert_eq!(waited(&tries, computer(1), false).await, 1000);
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
        let _busy = keep_trying(&tries, computer(1), 64);
        for _ in 0..20 {
            sleep(Duration::from_millis(3700)).await;
            assert!(waited(&tries, computer(2), true).await <= 1000);
        }
    }

    /// Some addresses that try again and again, each as often as it can, leave
    /// a place for somebody else.
    #[tokio::test(start_paused = true)]
    async fn some_addresses_do_not_take_all_the_places() {
        let tries = Arc::new(quiet());
        let others: Vec<_> = (1..=12)
            .map(|number| keep_trying(&tries, computer(number), 8))
            .collect();
        for _ in 0..20 {
            sleep(Duration::from_secs(5)).await;
            let waits = waited(&tries, computer(100), true).await;
            assert!(waits <= 500 * (others.len() as u128 + 1), "{waits} ms");
        }
    }

    /// Those who come at the same moment, one after the other.
    async fn at_once(tries: &Arc<Tries>, addresses: &[u16]) -> (JoinSet<Tried>, usize) {
        let mut waiting = JoinSet::new();
        let mut refused = 0;
        for number in addresses {
            let (tries, address) = (tries.clone(), computer(*number));
            waiting.spawn(async move { tries.look_at(address, || false).await });
            tokio::task::yield_now().await;
            while matches!(waiting.try_join_next(), Some(Ok(Tried::NotNow))) {
                refused += 1;
            }
        }
        (waiting, refused)
    }

    /// After this many wrong tries everybody has to wait.
    async fn wrong_for_long(tries: &Tries, address: u16) {
        for _ in 0..30 {
            waited(tries, computer(address), false).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn four_of_one_address_wait_and_no_more() {
        let tries = Arc::new(quiet());
        wrong_for_long(&tries, 1).await;
        let begun = Instant::now();
        let (mut waiting, refused) = at_once(&tries, &[1; 10]).await;
        assert_eq!(waiting.len(), WAITING_TRIES_OF_ONE_ADDRESS);
        assert_eq!(refused, 10 - WAITING_TRIES_OF_ONE_ADDRESS);
        // One that has had its turn leaves its place to the next one.
        let first = waiting.join_next().await;
        assert!(matches!(first, Some(Ok(Tried::WrongAgain))), "{first:?}");
        assert_eq!(begun.elapsed(), Duration::from_secs(10));
        // This one comes last, and it is right.
        assert_eq!(waited(&tries, computer(1), true).await, 40_000);
        // Those who were told to come later do not count as wrong, and whoever
        // gives up makes room as well.
        assert_eq!(waited(&tries, computer(1), false).await, 0);
        wrong_for_long(&tries, 1).await;
        let (waiting, _) = at_once(&tries, &[1; 10]).await;
        assert_eq!(waiting.len(), WAITING_TRIES_OF_ONE_ADDRESS);
        drop(waiting);
        tokio::task::yield_now().await;
        let (waiting, _) = at_once(&tries, &[1; 10]).await;
        assert_eq!(waiting.len(), WAITING_TRIES_OF_ONE_ADDRESS);
    }

    /// The second half of the places is for those who have none.
    #[tokio::test(start_paused = true)]
    async fn thirty_two_wait_altogether() {
        let tries = Arc::new(quiet());
        for number in 1..=100 {
            waited(&tries, computer(number), false).await;
        }
        let half = u16::try_from(WAITING_TRIES / 2).unwrap_or(u16::MAX);
        let twice: Vec<u16> = (1..=half).chain(1..=half).collect();
        let (first, refused) = at_once(&tries, &twice).await;
        assert_eq!(
            (first.len(), refused),
            (WAITING_TRIES / 2, WAITING_TRIES / 2)
        );
        let others: Vec<u16> = (half + 1..=2 * half + 5).collect();
        let (second, refused) = at_once(&tries, &others).await;
        assert_eq!((second.len(), refused), (WAITING_TRIES / 2, 5));
        drop((first, second));
        tokio::task::yield_now().await;
        assert_eq!(waited(&tries, computer(200), true).await, 500);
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
        let waits = tries.place(computer(9999));
        for number in 1..=2 * many {
            waited(&tries, computer(number), false).await;
        }
        let is_known = |number| tries.lines.lock().of_one.contains_key(&computer(number));
        assert_eq!(tries.lines.lock().of_one.len(), REMEMBERED_ADDRESSES);
        assert!(!is_known(0));
        // The last one is remembered, and so is one that waits.
        assert!(is_known(2 * many) && is_known(9999));
        drop(waits);
        waited(&tries, computer(3 * many), false).await;
        assert!(!is_known(9999));
    }

    #[tokio::test(start_paused = true)]
    async fn devices_do_not_wait_for_each_other() {
        let tries = Tries::new(Rule::DEVICES, |_, _| {});
        for number in 0..100 {
            assert_eq!(waited(&tries, computer(number), false).await, 0);
        }
        for _ in 0..7 {
            waited(&tries, computer(1), false).await;
        }
        assert_eq!(waited(&tries, computer(1), false).await, 8000);
        assert_eq!(waited(&tries, computer(2), true).await, 0);
    }

    /// Have sixty-four try at the same moment on several processors, each for a
    /// while, and return what has become of them.
    async fn a_crowd(tries: &Arc<Tries>, is_right: bool) -> Vec<Tried> {
        let mut crowd = JoinSet::new();
        for _ in 0..64 {
            let tries = tries.clone();
            crowd.spawn(async move {
                let look = || {
                    std::thread::sleep(Duration::from_millis(2));
                    is_right
                };
                let outcome = tries.look_at(computer(1), look);
                // Those who have to wait are left out.
                timeout(Duration::from_millis(700), outcome)
                    .await
                    .unwrap_or(Tried::WrongAgain)
            });
        }
        crowd.join_all().await
    }

    /// The devices of a bridge have one address.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn many_devices_can_come_from_one_address_at_once() {
        let tries = Arc::new(Tries::new(Rule::DEVICES, |_, _| {}));
        let crowd = a_crowd(&tries, true).await;
        assert_eq!(crowd, [Tried::Right; 64]);
        // The same once somebody there was wrong for long, and right in the end.
        for _ in 0..5 {
            tries.look_at(computer(1), || false).await;
        }
        assert_eq!(tries.look_at(computer(1), || true).await, Tried::Right);
        let crowd = a_crowd(&tries, true).await;
        assert_eq!(crowd, [Tried::Right; 64]);
    }

    /// A quarter of an hour later nothing is left of it.
    #[tokio::test(start_paused = true)]
    async fn wrong_tries_of_devices_are_forgotten_as_well() {
        let tries = Tries::new(Rule::DEVICES, |_, _| {});
        for _ in 0..12 {
            waited(&tries, computer(1), false).await;
        }
        advance(WRONG_TRIES_COUNT_FOR).await;
        assert_eq!(waited(&tries, computer(1), true).await, 0);
    }

    /// When all of them are wrong no more than sixteen wait, as when they come one
    /// after the other.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_crowd_that_is_wrong_does_not_wait_in_a_long_line() {
        let tries = Arc::new(Tries::new(Rule::DEVICES, |_, _| {}));
        let crowd = a_crowd(&tries, false).await;
        let count = |what| crowd.iter().filter(|tried| **tried == what).count();
        assert_eq!(count(Tried::Wrong), 4);
        // The fifth, and the sixteen that wait.
        assert_eq!(count(Tried::WrongAgain), 1 + 16);
        assert_eq!(count(Tried::NotNow), 64 - 21);
        let lines = tries.lines.lock();
        let line = lines.of_one.get(&computer(1));
        assert_eq!((lines.waiting, line.map(|line| line.here)), (0, Some(0)));
        drop(lines);
    }

    #[tokio::test(start_paused = true)]
    async fn it_is_said_now_and_then() {
        let said = Arc::new(Mutex::new(Vec::new()));
        let lines = said.clone();
        let tries = Tries::new(Rule::PEOPLE, move |address, times| {
            lines.lock().push((address, times));
        });
        let wrong = async |number: u16| {
            tries.look_at(computer(number), || false).await;
            std::mem::take(&mut *said.lock())
        };
        assert_eq!(wrong(7).await, [(computer(7), 1)]);
        assert_eq!(wrong(7).await, []);
        assert_eq!(wrong(8).await, [], "another one a moment later");
        advance(BETWEEN_LINES).await;
        assert_eq!(wrong(7).await, [], "it has been said of this one");
        assert_eq!(wrong(8).await, [(computer(8), 2)]);
        advance(BETWEEN_LINES_ABOUT_ONE).await;
        assert_eq!(wrong(7).await, [(computer(7), 3)]);
    }
}
