// SPDX-License-Identifier: Apache-2.0
//! What moves a clock: the computer, or a test.

use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use time::OffsetDateTime;
use tokio::time::Instant;

use super::Clock;
use super::zone::Zone;

/// The two things a computer knows about time.
#[derive(Debug, Clone, Copy)]
pub(super) struct Reading {
    /// The time it is, in UTC. Somebody can set it.
    pub shown: OffsetDateTime,
}

#[derive(Debug, Clone)]
pub(super) enum Hands {
    System,
    Test(Arc<Turned>),
}

impl Hands {
    pub const fn system() -> Self {
        Self::System
    }

    pub fn read(&self) -> Reading {
        match self {
            Self::System => Reading {
                shown: OffsetDateTime::now_utc(),
            },
            Self::Test(turned) => turned.read(),
        }
    }
}

/// How a test has turned its clock.
#[derive(Debug)]
pub(super) struct Turned {
    began: Instant,
    turns: Mutex<Turns>,
}

#[derive(Debug, Clone, Copy)]
struct Turns {
    /// What the clock would have shown when it began.
    start: OffsetDateTime,
    /// How much time the test has let pass.
    passed: Duration,
}

impl Turned {
    fn read(&self) -> Reading {
        let Turns { start, passed } = *self.turns.lock();
        Reading {
            shown: start + self.began.elapsed() + passed,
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
                start: moment.to_offset(time::UtcOffset::UTC),
                passed: Duration::ZERO,
            }),
        }))
    }

    /// The clock that is turned here, in UTC until it gets a zone
    /// ([`Clock::in_zone`]).
    #[must_use]
    pub fn clock(&self) -> Clock {
        Clock::new(Hands::Test(self.0.clone()), Zone::utc())
    }

    /// Let `time` pass.
    pub fn pass(&self, time: Duration) {
        self.0.turns.lock().passed += time;
    }

    /// Set the clock to `moment`, as somebody sets the clock of a computer:
    /// no time passes, and nobody is told.
    pub fn set(&self, moment: OffsetDateTime) {
        let mut turns = self.0.turns.lock();
        turns.start =
            moment.to_offset(time::UtcOffset::UTC) - self.0.began.elapsed() - turns.passed;
    }
}
