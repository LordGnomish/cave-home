// SPDX-License-Identifier: Apache-2.0
//! Whom the home waits for, and who makes way when others wait for the home.
//!
//! The home gives everybody time to say what they want, and to be done after
//! the answer ([`super::limits`]). While all places are taken, that time is
//! somebody else's: then whoever the home waits for makes way, after a short
//! time. Whoever has asked for something keeps the place.

use super::limits::{TIME_IN_A_CROWD, TIME_WHEN_OTHERS_WAIT};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep};

/// How often the home looks who can make way, while somebody waits.
const EVERY: Duration = Duration::from_millis(20);

/// Somebody who has connected, and how far they have come.
pub struct Caller {
    pub from: IpAddr,
    since: Instant,
    /// They were done with sending before the home had time for them.
    pub has_left: AtomicBool,
    /// The head of the request is there.
    pub has_begun: AtomicBool,
    /// All of the request is there, or enough of it to refuse it.
    pub has_asked: AtomicBool,
    /// The answer is a watch.
    pub is_watched: AtomicBool,
    /// The answer has left the home.
    pub is_answered: AtomicBool,
    makes_way: AtomicBool,
    hears: Notify,
}

/// What the home waits for. Who comes first here makes way first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum WaitsFor {
    /// Nobody knows yet what they want.
    Head,
    /// They have their answer, or it is on its way through the system.
    End,
    /// It can be long, and the way slow.
    Body,
}

impl Caller {
    pub fn new(from: IpAddr) -> Self {
        Self {
            from,
            since: Instant::now(),
            has_left: AtomicBool::new(false),
            has_begun: AtomicBool::new(false),
            has_asked: AtomicBool::new(false),
            is_watched: AtomicBool::new(false),
            is_answered: AtomicBool::new(false),
            makes_way: AtomicBool::new(false),
            hears: Notify::new(),
        }
    }

    /// `None` if it is they who wait for the home.
    fn waited_for(&self) -> Option<WaitsFor> {
        let is = |flag: &AtomicBool| flag.load(Ordering::Relaxed);
        if is(&self.is_answered) {
            Some(WaitsFor::End)
        } else if !is(&self.has_begun) {
            Some(WaitsFor::Head)
        } else if !is(&self.has_asked) {
            Some(WaitsFor::Body)
        } else {
            None
        }
    }

    /// Wait until they have to make way for somebody else. Poll the connection
    /// first: what has arrived in the last moment counts.
    pub async fn has_to_go(&self) {
        loop {
            self.hears.notified().await;
            if self.waited_for().is_some() {
                return;
            }
            self.makes_way.store(false, Ordering::Relaxed);
        }
    }
}

/// All who are connected, in the order in which they came.
#[derive(Clone, Default)]
pub struct Crowd(Arc<Mutex<Callers>>);

#[derive(Default)]
struct Callers {
    count: u64,
    there: BTreeMap<u64, Arc<Caller>>,
}

/// Somebody who is there until this is dropped.
pub struct Present {
    pub caller: Arc<Caller>,
    number: u64,
    crowd: Crowd,
}

impl Crowd {
    pub fn joined_by(&self, caller: Caller) -> Present {
        let caller = Arc::new(caller);
        let mut callers = self.callers();
        callers.count += 1;
        let number = callers.count;
        callers.there.insert(number, caller.clone());
        drop(callers);
        Present {
            caller,
            number,
            crowd: self.clone(),
        }
    }

    /// As long as this is polled somebody has no place: one after the other
    /// makes way, and `is_known` is set. If it was set before nobody has more
    /// than [`TIME_IN_A_CROWD`].
    pub async fn makes_way(&self, is_known: &AtomicBool) -> Infallible {
        let patience = if is_known.load(Ordering::Relaxed) {
            TIME_IN_A_CROWD
        } else {
            TIME_WHEN_OTHERS_WAIT
        };
        loop {
            if let Some(caller) = self.next_to_go(patience) {
                caller.makes_way.store(true, Ordering::Relaxed);
                caller.hears.notify_one();
                is_known.store(true, Ordering::Relaxed);
            }
            sleep(EVERY).await;
        }
    }

    /// Who makes way next, of those the home has waited for that long.
    fn next_to_go(&self, patience: Duration) -> Option<Arc<Caller>> {
        let callers = self.callers();
        let is_free = |caller: &&Arc<Caller>| {
            caller.since.elapsed() >= patience && !caller.makes_way.load(Ordering::Relaxed)
        };
        let waited_for = callers.there.values().filter(is_free);
        let waited_for = waited_for.filter_map(|caller| Some((caller.waited_for()?, caller)));
        // The first one of several is the one who has been there longest.
        let next = waited_for.min_by_key(|(what, _)| *what);
        let next = next.map(|(_, caller)| caller.clone());
        drop(callers);
        next
    }

    fn callers(&self) -> MutexGuard<'_, Callers> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Present {
    fn drop(&mut self) {
        self.crowd.callers().there.remove(&self.number);
    }
}

#[cfg(test)]
mod tests {
    use super::{Caller, Crowd, EVERY, Present};
    use crate::own_port::limits::{TIME_IN_A_CROWD, TIME_WHEN_OTHERS_WAIT};
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tokio::time::{Instant, sleep, timeout};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Somebody who has come as far as `has` says.
    fn somebody(crowd: &Crowd, has: impl Fn(&Caller) -> Vec<&AtomicBool>) -> Present {
        let present = crowd.joined_by(Caller::new(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        for flag in has(&present.caller) {
            flag.store(true, Ordering::Relaxed);
        }
        present
    }

    /// How long it takes until `present` has to go while somebody waits, `None`
    /// if it does not within a minute.
    async fn goes_after(crowd: &Crowd, present: &Present, is_known: bool) -> Option<Duration> {
        let begun = Instant::now();
        let is_known = AtomicBool::new(is_known);
        let goes = tokio::select! {
            biased;
            () = present.caller.has_to_go() => true,
            never = crowd.makes_way(&is_known) => match never {},
            () = sleep(Duration::from_secs(60)) => false,
        };
        goes.then(|| begun.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn one_after_the_other_makes_way() {
        let crowd = Crowd::default();
        let body = somebody(&crowd, |it| vec![&it.has_begun]);
        let end = somebody(&crowd, |it| {
            vec![&it.has_begun, &it.has_asked, &it.is_answered]
        });
        let first = somebody(&crowd, |_| vec![]);
        let second = somebody(&crowd, |_| vec![]);
        let mut stay = vec![body, end, second, first];
        while let Some(present) = stay.pop() {
            assert!(goes_after(&crowd, &present, true).await.is_some());
            let is_told = |other: &Present| other.caller.makes_way.load(Ordering::Relaxed);
            assert!(!stay.iter().any(is_told), "{} were left", stay.len());
        }
        assert!(crowd.callers().there.is_empty());
    }

    /// Nobody is waited for who takes a while to go.
    #[tokio::test(start_paused = true)]
    async fn if_one_does_not_go_the_next_one_does() {
        let crowd = Crowd::default();
        let slow = somebody(&crowd, |_| vec![]);
        let next = somebody(&crowd, |_| vec![]);
        let took = goes_after(&crowd, &next, true).await;
        assert!(took.is_some_and(|took| took <= TIME_IN_A_CROWD + 3 * EVERY));
        assert!(slow.caller.makes_way.load(Ordering::Relaxed));
    }

    #[tokio::test(start_paused = true)]
    async fn a_crowd_is_known_when_somebody_has_to_go() {
        let crowd = Crowd::default();
        let _present = somebody(&crowd, |_| vec![]);
        let is_known = AtomicBool::new(false);
        for (time, expected) in [(TIME_WHEN_OTHERS_WAIT / 2, false), (2 * EVERY, true)] {
            if expected {
                sleep(TIME_WHEN_OTHERS_WAIT / 2).await;
            }
            assert!(timeout(time, crowd.makes_way(&is_known)).await.is_err());
            assert_eq!(is_known.load(Ordering::Relaxed), expected);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn everybody_has_some_time() {
        for (is_known, time) in [(false, TIME_WHEN_OTHERS_WAIT), (true, TIME_IN_A_CROWD)] {
            let crowd = Crowd::default();
            let present = somebody(&crowd, |_| vec![]);
            let took = goes_after(&crowd, &present, is_known).await;
            assert!(took.is_some_and(|took| took >= time), "{took:?}");
            assert!(
                took.is_some_and(|took| took <= time + 2 * EVERY),
                "{took:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn whoever_waits_for_the_home_keeps_the_place() {
        let crowd = Crowd::default();
        let asked = somebody(&crowd, |it| vec![&it.has_begun, &it.has_asked]);
        assert_eq!(goes_after(&crowd, &asked, true).await, None);
    }

    /// It has asked for something between the word and its turn.
    #[tokio::test(start_paused = true)]
    async fn whoever_asks_in_the_last_moment_stays() -> TestResult {
        let crowd = Crowd::default();
        let present = somebody(&crowd, |_| vec![]);
        let is_known = AtomicBool::new(true);
        let waits = timeout(2 * TIME_IN_A_CROWD, crowd.makes_way(&is_known)).await;
        assert!(waits.is_err());
        present.caller.has_begun.store(true, Ordering::Relaxed);
        present.caller.has_asked.store(true, Ordering::Relaxed);
        let goes = timeout(TIME_WHEN_OTHERS_WAIT, present.caller.has_to_go()).await;
        assert!(goes.is_err());
        // When the home waits for it again it can make way.
        present.caller.is_answered.store(true, Ordering::Relaxed);
        assert!(goes_after(&crowd, &present, true).await.is_some());
        Ok(())
    }
}
