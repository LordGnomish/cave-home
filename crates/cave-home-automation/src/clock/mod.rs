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
//!
//! A clock can also know where it stands ([`Clock::set_place`]): then it knows
//! when the sun rises and sets there.

mod alarms;
mod hands;
mod moments;
mod times;
mod zone;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::RwLock;
use time::{OffsetDateTime, PrimitiveDateTime, UtcOffset};

pub use hands::TestClock;
pub use times::{Weekday, time_of_day};
pub use zone::UnknownZone;

use alarms::Alarms;
use hands::Hands;
use zone::Zone;

use crate::place::Place;

pub(crate) use alarms::Alarm;
pub(crate) use moments::{Horizon, Moments, SunTime};
pub(crate) use times::{LAST_HOUR, LAST_MINUTE, Numbers, Times};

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
    /// Where the clock stands, if somebody has said it. All copies of a face
    /// have the same.
    place: Arc<RwLock<Option<Place>>>,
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
        let clock = Self::new(self.0.face.hands.clone(), Zone::named(name)?);
        *clock.0.face.place.write() = self.place();
        Ok(clock)
    }

    fn new(hands: Hands, zone: Zone) -> Self {
        let face = Face {
            hands,
            zone,
            place: Arc::default(),
        };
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

    /// Where the clock stands, if it knows that.
    #[must_use]
    pub fn place(&self) -> Option<Place> {
        *self.0.face.place.read()
    }

    /// Say where the clock stands, or with `None` that nobody knows. From now
    /// on everything that goes by the sun goes by the sun there.
    ///
    /// The clock keeps this for as long as it is there, and tells nobody.
    pub fn set_place(&self, place: Option<Place>) {
        *self.0.face.place.write() = place;
        self.0.alarms.has_moved();
    }

    /// Waits for `time` from now on. It is no matter for this whether somebody
    /// sets the clock.
    pub fn sleep(&self, time: Duration) -> impl Future<Output = ()> + Send + use<> {
        // From now on, not from the moment somebody begins to wait.
        self.sleep_until(self.running().saturating_add(time))
    }

    /// Waits until the clock has been [running](Self::running) for `end`.
    pub(crate) fn sleep_until(&self, end: Duration) -> impl Future<Output = ()> + Send + use<> {
        let hands = self.0.face.hands.clone();
        async move { hands.sleep_until(end).await }
    }

    /// How long this clock has been running, which nobody can set.
    #[must_use]
    pub fn running(&self) -> Duration {
        self.0.face.hands.read().running
    }

    /// `moment` as people in the time zone of this clock write it.
    #[must_use]
    pub fn show(&self, moment: OffsetDateTime) -> OffsetDateTime {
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

    /// The time in UTC and how long the clock has been running, both of one
    /// look: whoever compares the two sees whether somebody has set it.
    pub(crate) fn look(&self) -> (OffsetDateTime, Duration) {
        let reading = self.0.face.hands.read();
        (reading.shown, reading.running)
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

    /// A lamp that is on since October was switched on in summer time.
    #[test]
    fn a_moment_is_shown_in_the_time_people_had_then() -> Result<(), UnknownZone> {
        let hands = TestClock::at(datetime!(2026-12-24 9:00 UTC));
        let clock = hands.clock().in_zone("Europe/Berlin")?;
        // Today it is winter time, which says nothing about October.
        assert_eq!(
            clock.now().offset(),
            datetime!(2026-12-24 10:00 +1).offset()
        );
        for (moment, shown) in [
            // The clocks were turned back on 25 October at one o'clock UTC.
            (
                datetime!(2026-10-25 0:59 UTC),
                datetime!(2026-10-25 2:59 +2),
            ),
            (
                datetime!(2026-10-25 1:00 UTC),
                datetime!(2026-10-25 2:00 +1),
            ),
            // Another day there than in UTC.
            (
                datetime!(2026-08-31 22:30 UTC),
                datetime!(2026-09-01 0:30 +2),
            ),
            // It does not matter in which zone the moment is written.
            (
                datetime!(2026-12-23 23:30 -5),
                datetime!(2026-12-24 5:30 +1),
            ),
        ] {
            let there = clock.show(moment);
            assert_eq!(there, shown);
            assert_eq!(there.offset(), shown.offset());
            assert_eq!((there.day(), there.hour()), (shown.day(), shown.hour()));
        }
        Ok(())
    }
}
