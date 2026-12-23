// SPDX-License-Identifier: Apache-2.0
//! The time of a home: what its clock shows, and in which time zone.
//!
//! "At seven" is seven on the clock in the kitchen, in summer and in winter,
//! and on the two days on which somebody has to turn that clock. So a
//! [`Clock`] has a time zone besides the time: the one it is given by name,
//! or that of the computer.
//!
//! Everything in a home goes by the clock of its
//! [`StateMachine`](crate::state::StateMachine): when a state has changed,
//! what time it is for a condition, and how long something has to wait.
//! A test gives it one that it can turn ([`TestClock`]).

mod alarms;
mod hands;
mod times;
mod zone;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use time::{OffsetDateTime, PrimitiveDateTime, UtcOffset};

pub use hands::TestClock;
pub use times::Weekday;
pub use zone::UnknownZone;

use alarms::Alarms;
use hands::Hands;
use zone::Zone;

pub(crate) use alarms::Alarm;
pub(crate) use times::{LAST_HOUR, LAST_MINUTE, Numbers, Times, time_of_day};

/// A clock, and the time zone whose time it shows. A clone is the same clock.
#[derive(Clone)]
pub struct Clock(Arc<Inner>);

struct Inner {
    face: Face,
    alarms: Alarms,
}

/// What makes the time a clock shows.
#[derive(Clone)]
struct Face {
    hands: Hands,
    zone: Zone,
}

impl Clock {
    /// The clock of this computer, in its time zone as it is now. A computer
    /// that has none goes by UTC, and so does this.
    #[must_use]
    pub fn system() -> Self {
        Self::new(Hands::system(), Zone::system())
    }

    /// The same clock in the time zone `name`, which is one of the names of
    /// the IANA database: `Europe/Istanbul`.
    ///
    /// # Errors
    /// There is no such name.
    pub fn in_zone(self, name: &str) -> Result<Self, UnknownZone> {
        Ok(Self::new(self.0.face.hands.clone(), Zone::named(name)?))
    }

    fn new(hands: Hands, zone: Zone) -> Self {
        let face = Face { hands, zone };
        Self(Arc::new(Inner {
            alarms: Alarms::new(face.clone()),
            face,
        }))
    }

    /// The time it is, as people in the time zone write it.
    #[must_use]
    pub fn now(&self) -> OffsetDateTime {
        self.0.face.zone.show(self.utc_now())
    }

    /// The name of the time zone, if it has one: a computer can be given the
    /// rules of a zone without its name.
    #[must_use]
    pub fn zone(&self) -> Option<&str> {
        self.0.face.zone.name()
    }

    /// Waits for `time` from now on. It is no matter for this whether somebody
    /// sets the clock.
    pub(crate) fn sleep(&self, time: Duration) -> impl Future<Output = ()> + Send + 'static {
        // From now on, not from the moment somebody begins to wait.
        self.sleep_until(self.running() + time)
    }

    /// Waits until the clock has been [running](Self::running) for `end`.
    pub(crate) fn sleep_until(&self, end: Duration) -> impl Future<Output = ()> + Send + 'static {
        let hands = self.0.face.hands.clone();
        async move { hands.sleep_until(end).await }
    }

    /// How long this clock has been running, which nobody can set.
    pub(crate) fn running(&self) -> Duration {
        self.0.face.hands.read().running
    }

    /// `moment` as this clock would show it.
    pub(crate) fn show(&self, moment: OffsetDateTime) -> OffsetDateTime {
        self.0.face.zone.show(moment)
    }

    /// What people call the time of this clock at `moment`: `CET`, `CEST`.
    pub(crate) fn zone_name_at(&self, moment: OffsetDateTime) -> String {
        self.0.face.zone.name_at(moment)
    }

    /// How far this clock is from UTC when it shows `wall`.
    pub(crate) fn offset_at(&self, wall: PrimitiveDateTime) -> UtcOffset {
        self.0.face.zone.offset_at(wall)
    }

    pub(crate) fn utc_now(&self) -> OffsetDateTime {
        self.0.face.hands.read().shown
    }
}

/// [`Clock::system`]
impl Default for Clock {
    fn default() -> Self {
        Self::system()
    }
}

impl fmt::Debug for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clock")
            .field("zone", &self.zone())
            .field("now", &self.now())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;
    use tokio::time::Instant;

    /// Somebody can say how long to wait and wait later.
    #[tokio::test(start_paused = true)]
    async fn a_wait_counts_from_the_moment_it_is_made() {
        let hands = TestClock::at(datetime!(2026-12-24 9:00 UTC));
        let began = Instant::now();
        let wait = hands.clock().sleep(Duration::from_secs(30));
        hands.pass(Duration::from_secs(20));
        wait.await;
        assert_eq!(began.elapsed().as_secs(), 10);
    }
}
