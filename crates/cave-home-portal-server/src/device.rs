// SPDX-License-Identifier: Apache-2.0
//! The page of one device, and what it is told while it is open.

use crate::changes::Changes;
use crate::view;
use cave_home_hub::{Clock, Home};
use cave_home_portal::area::{Area, Domain, Entity};
use cave_home_portal::live::{device_changed, panel_changed};
use cave_home_portal::moment::Moment;
use cave_home_portal::page::{DeviceView, Pages};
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
        let reported = view::noted(&shown, reported, changes);
        let mut states = HashMap::from([(shown.id.clone(), reported)]);
        let mut others = Vec::new();
        for entity in home.entities().list() {
            if entity.entity_id == id || !is_one_device(home, id, &entity.entity_id) {
                continue;
            }
            let state = home.states().get(&entity.entity_id);
            let other = state.and_then(|state| view::placed(home, &state));
            if let Some((other, reported)) = other {
                let reported = view::noted(&other, reported, changes);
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

    /// Its page.
    pub fn page(&self, pages: &Pages<'_>) -> String {
        pages.device(&DeviceView {
            device: &self.shown,
            changed: self.changed,
            others: &self.others,
            states: &self.states,
            rooms: &self.rooms,
        })
    }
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
    let reported = view::noted(&device, reported, changes);
    if id == shown {
        let when = moment(home.clock(), changes.since(id));
        return Some(panel_changed(pages, &device, Some(&reported), when));
    }
    let tile = is_one_device(home, shown, id);
    let tile = tile.then(|| device_changed(pages, &device, Some(&reported)));
    let is_an_alarm = view::kind(shown) == Some(Domain::Alarm);
    if is_an_alarm && view::is_open(&state).is_some() {
        // Its page says which windows are open, and has the tiles of its own ones.
        let panel = news(home, changes, pages, shown, shown)?;
        return Some(panel + &tile.unwrap_or_default());
    }
    tile
}

/// Whether two entities are parts of one device. Many are of none.
fn is_one_device(home: &Home, one: &str, other: &str) -> bool {
    let device = |id: &str| home.entities().get(id).and_then(|entity| entity.device_id);
    device(one).is_some_and(|one| device(other) == Some(one))
}

/// When something has changed last by `clock`, if it has.
fn moment(clock: &Clock, then: Option<OffsetDateTime>) -> Option<Moment> {
    let moment = view::moment(clock, then?);
    // Not tomorrow: somebody may have set the clock back.
    let days_ago = moment.days_ago.max(0);
    Some(Moment { days_ago, ..moment })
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
