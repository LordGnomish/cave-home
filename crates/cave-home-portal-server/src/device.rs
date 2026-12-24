// SPDX-License-Identifier: Apache-2.0
//! The page of one device, and what it is told while it is open.

use crate::changes::Changes;
use crate::past::{Asked, Forgotten, Past};
use crate::view;
use cave_home_hub::{Clock, Home};
use cave_home_portal::area::{Area, Entity};
use cave_home_portal::live::{device_changed, panel_changed};
use cave_home_portal::moment::Moment;
use cave_home_portal::page::{DeviceView, Pages, PastView};
use cave_home_portal::past::{self, Recent, Span};
use cave_home_portal::viewmodel::EntityState;
use std::collections::HashMap;
use time::OffsetDateTime;

/// A device at one moment, with everything its page shows.
pub struct Device {
    shown: Entity,
    /// `None` if it has not changed since the home was started.
    changed: Option<Moment>,
    /// What belongs to the same device, in the order of the ids.
    others: Vec<Entity>,
    states: HashMap<String, EntityState>,
    rooms: Vec<Area>,
}

impl Device {
    /// The device `id` as it is now, `None` if the home has none that a page
    /// can show.
    pub fn of(home: &Home, changes: &Changes, id: &str) -> Option<Self> {
        let state = home.states().get(id)?;
        let (shown, reported) = view::placed(home, &state)?;
        let mut states = HashMap::from([(shown.id.clone(), reported)]);
        let mut others = Vec::new();
        for entity in home.entities().list() {
            if entity.entity_id == id || !is_one_device(home, id, &entity.entity_id) {
                continue;
            }
            let state = home.states().get(&entity.entity_id);
            let other = state.and_then(|state| view::placed(home, &state));
            if let Some((other, reported)) = other {
                states.insert(other.id.clone(), reported);
                others.push(other);
            }
        }
        Some(Self {
            shown,
            changed: moment(home.clock(), changes.since(id)),
            others,
            states,
            rooms: view::rooms(home),
        })
    }

    /// What it has done in the time `span`, `None` if nobody remembers that.
    pub async fn past(&self, home: &Home, past: &Past, span: Span) -> Option<Remembered> {
        let past = past.0.as_ref()?;
        let state = self.states.get(&self.shown.id)?;
        let clock = home.clock().clone();
        let asked = Asked {
            id: self.shown.id.clone(),
            domain: self.shown.domain,
            wanted: past::wanted(self.shown.domain, state)?,
            span,
            now: milliseconds(clock.now()),
        };
        let recent = match past.recent(asked).await {
            Ok(recent) => Some(recent),
            Err(Forgotten::NotNow) => None,
            Err(Forgotten::Nothing) => return None,
        };
        Some(Remembered {
            span,
            recent,
            clock,
        })
    }

    /// Its page.
    pub fn page(&self, pages: &Pages<'_>, past: Option<&Remembered>) -> String {
        let when = |at| past.map_or(NEVER, |past| past.when(at));
        pages.device(&DeviceView {
            device: &self.shown,
            changed: self.changed,
            past: past.map(|past| PastView {
                span: past.span,
                recent: past.recent.as_ref(),
                when: &when,
            }),
            others: &self.others,
            states: &self.states,
            rooms: &self.rooms,
        })
    }
}

/// What somebody remembers of a device, and the clock that tells the time.
pub struct Remembered {
    span: Span,
    recent: Option<Recent>,
    clock: Clock,
}

impl Remembered {
    /// The moment `at`, in milliseconds since 1970.
    fn when(&self, at: i64) -> Moment {
        let then = OffsetDateTime::from_unix_timestamp_nanos(i128::from(at) * 1_000_000);
        moment(&self.clock, then.ok()).unwrap_or(NEVER)
    }
}

/// In place of a time that no calendar has.
const NEVER: Moment = Moment {
    days_ago: 0,
    year: 1970,
    month: 1,
    day: 1,
    hour: 0,
    minute: 0,
};

fn milliseconds(time: OffsetDateTime) -> i64 {
    i64::try_from(time.unix_timestamp_nanos().div_euclid(1_000_000)).unwrap_or(i64::MAX)
}

/// The event about `id` for somebody who has the page of the device `shown`
/// open, `None` if `id` is not on it.
pub fn news(
    home: &Home,
    changes: &Changes,
    pages: &Pages<'_>,
    shown: &str,
    id: &str,
) -> Option<String> {
    let state = home.states().get(id)?;
    let (device, reported) = view::placed(home, &state)?;
    if id == shown {
        let when = moment(home.clock(), changes.since(id));
        return Some(panel_changed(pages, &device, Some(&reported), when));
    }
    is_one_device(home, shown, id).then(|| device_changed(pages, &device, Some(&reported)))
}

/// Whether two entities are parts of one device. Many are of none.
fn is_one_device(home: &Home, one: &str, other: &str) -> bool {
    let device = |id: &str| home.entities().get(id).and_then(|entity| entity.device_id);
    device(one).is_some_and(|one| device(other) == Some(one))
}

/// The moment `then` by `clock`, if there was one.
fn moment(clock: &Clock, then: Option<OffsetDateTime>) -> Option<Moment> {
    let (now, then) = (clock.now(), clock.show(then?));
    // Not below zero: somebody may have set the clock back.
    let days_ago = (now.date() - then.date()).whole_days().try_into();
    Some(Moment {
        days_ago: days_ago.unwrap_or(0),
        year: then.year(),
        month: then.month().into(),
        day: then.day(),
        hour: then.hour(),
        minute: then.minute(),
    })
}

#[cfg(test)]
mod tests {
    use super::moment;
    use crate::testing::TestResult;
    use cave_home_hub::TestClock;
    use time::macros::datetime;

    #[test]
    fn since_when_is_said_by_the_clock_of_the_home() -> TestResult {
        // It is ten past one at night in Berlin, and still yesterday in UTC.
        let hands = TestClock::at(datetime!(2026-10-26 0:10 UTC));
        let clock = hands.clock().in_zone("Europe/Berlin")?;
        for (then, days_ago, day, time) in [
            (datetime!(2026-10-26 0:09 UTC), 0, 26, (1, 9)),
            (datetime!(2026-10-25 23:00 UTC), 0, 26, (0, 0)),
            (datetime!(2026-10-25 22:59 UTC), 1, 25, (23, 59)),
            // In the night before that the clocks were turned back.
            (datetime!(2026-10-25 1:00 UTC), 1, 25, (2, 0)),
            (datetime!(2026-10-25 0:59 UTC), 1, 25, (2, 59)),
            (datetime!(2026-10-24 22:00 UTC), 1, 25, (0, 0)),
            (datetime!(2026-10-24 21:59 UTC), 2, 24, (23, 59)),
            // Somebody has set the clock back since.
            (datetime!(2026-10-27 12:00 UTC), 0, 27, (13, 0)),
        ] {
            let moment = moment(&clock, Some(then)).ok_or("no moment")?;
            assert_eq!((moment.days_ago, moment.day), (days_ago, day), "{then}");
            assert_eq!((moment.hour, moment.minute), time, "{then}");
            assert_eq!((moment.year, moment.month), (2026, 10));
        }
        assert_eq!(moment(&clock, None), None);
        Ok(())
    }
}
