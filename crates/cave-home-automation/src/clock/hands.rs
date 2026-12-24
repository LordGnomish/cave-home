// SPDX-License-Identifier: Apache-2.0
//! What moves a clock: the computer, or a test.

use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use time::{OffsetDateTime, UtcOffset};
use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until, timeout};

use super::Clock;
use super::zone::{UnknownZone, Zone};

/// The two things a computer knows about time.
#[derive(Debug, Clone, Copy)]
pub(super) struct Reading {
    /// The time it is, in UTC. Somebody can set it.
    pub shown: OffsetDateTime,
    /// How long the clock has been running. Nobody can set this. The time in
    /// which the computer sleeps does not count.
    pub running: Duration,
}

#[derive(Debug, Clone)]
pub(super) enum Hands {
    /// Those of the computer, looked at from this moment on.
    System(Instant),
    Test(Arc<Turned>),
}

impl Hands {
    pub fn system() -> Self {
        Self::System(Instant::now())
    }

    pub fn read(&self) -> Reading {
        match self {
            Self::System(began) => Reading {
                shown: OffsetDateTime::now_utc(),
                running: began.elapsed(),
            },
            Self::Test(turned) => turned.read(),
        }
    }

    /// The time zone of the computer as it is now, `None` if it has none.
    pub fn zone(&self) -> Option<Zone> {
        match self {
            Self::System(_) => Zone::system(),
            Self::Test(turned) => Some(turned.turns.lock().zone.clone()),
        }
    }

    /// Waits until the clock has been [running](Reading::running) for `time`,
    /// however it is set in the meantime.
    pub async fn sleep_until(&self, time: Duration) {
        match self {
            Self::System(began) => match began.checked_add(time) {
                Some(end) => sleep_until(end).await,
                // Longer than there is a time for.
                None => std::future::pending().await,
            },
            Self::Test(turned) => turned.sleep_until(time).await,
        }
    }
}

/// How a test has turned its clock.
#[derive(Debug)]
pub(super) struct Turned {
    began: Instant,
    turns: Mutex<Turns>,
    /// Told when the test lets time pass.
    passes: Notify,
}

#[derive(Debug)]
struct Turns {
    /// What the clock would have shown when it began.
    start: OffsetDateTime,
    /// How much time the test has let pass.
    passed: Duration,
    zone: Zone,
}

impl Turned {
    fn read(&self) -> Reading {
        let Turns { start, passed, .. } = *self.turns.lock();
        let running = self.began.elapsed() + passed;
        Reading {
            shown: start + running,
            running,
        }
    }

    async fn sleep_until(&self, time: Duration) {
        loop {
            // Before the look at the clock, so that no time passes unseen
            // between the two.
            let passes = self.passes.notified();
            let left = time.saturating_sub(self.read().running);
            if left.is_zero() || timeout(left, passes).await.is_err() {
                return;
            }
        }
    }
}

/// A clock for tests: it begins at a certain moment and goes with the time of
/// Tokio from there, which stands still in a test with `start_paused` until
/// everybody waits.
///
/// ```
/// use cave_home_automation::clock::TestClock;
/// use std::time::Duration;
/// use time::macros::datetime;
///
/// let hands = TestClock::at(datetime!(2027-06-01 18:30:00 UTC));
/// let clock = hands.clock().in_zone("Europe/Istanbul")?;
/// assert_eq!(clock.now().hour(), 21);
/// hands.pass(Duration::from_secs(3 * 3600));
/// assert_eq!(clock.now().day(), 2);
/// # Ok::<(), cave_home_automation::clock::UnknownZone>(())
/// ```
#[derive(Debug, Clone)]
pub struct TestClock(Arc<Turned>);

impl TestClock {
    #[must_use]
    pub fn at(moment: OffsetDateTime) -> Self {
        Self(Arc::new(Turned {
            began: Instant::now(),
            turns: Mutex::new(Turns {
                start: moment.to_offset(UtcOffset::UTC),
                passed: Duration::ZERO,
                zone: Zone::utc(),
            }),
            passes: Notify::new(),
        }))
    }

    /// The clock that is turned here, in UTC until it gets a zone
    /// ([`Clock::in_zone`], or [`set_zone`](Self::set_zone)).
    #[must_use]
    pub fn clock(&self) -> Clock {
        Clock::of_a_computer(Hands::Test(self.0.clone()))
    }

    /// Let `time` pass. Whoever has waited for this long goes on.
    pub fn pass(&self, time: Duration) {
        self.0.turns.lock().passed += time;
        self.0.passes.notify_waiters();
    }

    /// Set the clock to `moment`, as somebody sets the clock of a computer:
    /// no time passes, and nobody is told.
    pub fn set(&self, moment: OffsetDateTime) {
        let mut turns = self.0.turns.lock();
        turns.start = moment.to_offset(UtcOffset::UTC) - self.0.began.elapsed() - turns.passed;
    }

    /// Give the computer of the clock the time zone `name`, as somebody who puts
    /// that right: nobody is told ([`Clock::refresh_zone`]).
    ///
    /// # Errors
    /// There is no such name.
    pub fn set_zone(&self, name: &str) -> Result<(), UnknownZone> {
        self.0.turns.lock().zone = Zone::named(name)?;
        Ok(())
    }
}
