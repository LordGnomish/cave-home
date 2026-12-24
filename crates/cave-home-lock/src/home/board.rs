// SPDX-License-Identifier: Apache-2.0
//! What the home has of the locks, whichever way they are reached.
//!
//! A lock with a connection of its own can be known to a bridge as well. It is
//! in the home once: by its own connection, which says more and says it at once,
//! and otherwise by the first bridge that reaches it.

use super::codes::{self, Kind, NukiId};
use super::orders::{Guard, Handle, Order};
use super::story::{Deed, Story};
use super::things::{Looks, PLATFORM, Report, Which};
use super::words::{NotDone, one_line};
use super::{LOG, MAX_DEVICES};
use cave_home_hub::{
    Attributes, Context, Control, Event, EventOrigin, Home, NewEntity, OwnEntity, Refused,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::format_description;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// The event for a ring, as in Home Assistant (`components/nuki/coordinator.py`).
const NUKI_EVENT: &str = "nuki_event";

/// The one kind of event a bell has, as Home Assistant calls it
/// (`DoorbellEventType`, `components/event/const.py`).
const RING: &str = "ring";

/// Who speaks for a lock. A smaller one goes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// The lock itself, over the broker of the home.
    Itself,
    /// The bridge with this number.
    Bridge(usize),
}

/// What the home knows of a lock that has been in it before. It says what the lock
/// is, and not how it is.
pub struct Remembered {
    pub kind: Kind,
    pub model: &'static str,
    pub name: Option<String>,
    pub firmware: Option<String>,
}

/// Every lock in the home.
pub struct Board {
    home: Home,
    looks: Looks,
    guard: Arc<Guard>,
    places: BTreeMap<NukiId, Place>,
    /// Whether the log says that there is no room for another lock.
    is_said_full: bool,
}

struct Place {
    source: Source,
    report: Report,
    handle: Handle,
    story: Story,
    things: BTreeMap<Which, Thing>,
    /// When somebody has rung last.
    rung: Option<String>,
}

/// An entity as the home has it.
struct Thing {
    own: OwnEntity,
    entity: NewEntity,
    /// What was reported last, since it has been available.
    state: Option<(String, Attributes)>,
}

impl Board {
    pub const fn new(home: Home, looks: Looks, guard: Arc<Guard>) -> Self {
        Self {
            home,
            looks,
            guard,
            places: BTreeMap::new(),
            is_said_full: false,
        }
    }

    /// Whether `source` speaks for the lock `id`, or would if it reached it.
    pub fn listens_to(&self, source: Source, id: NukiId, is_there: bool) -> bool {
        self.places.get(&id).is_none_or(|place| {
            place.source == source || is_there && (source < place.source || !place.report.is_there)
        })
    }

    /// Have the home show what `source` says about a lock. `orders` is the way
    /// to it. Nothing happens if somebody else speaks for the lock.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn show(
        &mut self,
        source: Source,
        report: Report,
        orders: &mpsc::Sender<Order>,
    ) -> Result<(), Refused> {
        let id = report.id;
        if !self.listens_to(source, id, report.is_there) || !self.has_room(id, &report.name) {
            return Ok(());
        }
        let before = self.places.remove(&id).filter(|place| {
            // Another way to it is another beginning.
            place.source == source && place.handle.kind == report.kind
        });
        let mut place = before.unwrap_or_else(|| Place {
            source,
            report: report.clone(),
            handle: Handle {
                id,
                kind: report.kind,
                orders: orders.clone(),
                guard: self.guard.clone(),
            },
            story: Story::default(),
            things: BTreeMap::new(),
            rung: None,
        });
        match report.moved_to().filter(|_| report.is_there) {
            Some(state) => place.story.is_in(state, Instant::now().into_std()),
            None => place.story.is_lost(),
        }
        let is_news = place.things.is_empty() || place.report != report;
        place.report = report;
        let shown = place.show(&self.home, &self.looks, is_news);
        self.places.insert(id, place);
        shown
    }

    /// The lock `id` is about to do something, as `source` says.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hears_of(&mut self, source: Source, id: NukiId, deed: Deed) -> Result<(), Refused> {
        let place = self.places.get_mut(&id);
        let Some(place) = place.filter(|place| place.source == source) else {
            return Ok(());
        };
        place.story.hears_of(deed, Instant::now().into_std());
        place.show(&self.home, &self.looks, false)
    }

    /// What the clock of the home says.
    pub fn now(&self) -> OffsetDateTime {
        self.home.clock().now()
    }

    /// Somebody rings at the Opener `id`, as `source` says.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn rings(&mut self, source: Source, id: NukiId) -> Result<(), Refused> {
        let place = self.places.get_mut(&id);
        let Some(place) = place.filter(|place| place.source == source) else {
            return Ok(());
        };
        place.rung = Some(moment(self.home.clock().now()));
        let lock = place.things.get(&Which::Lock);
        let data = json!({
            "entity_id": lock.and_then(|lock| lock.own.id()),
            "type": RING,
        });
        place.show(&self.home, &self.looks, false)?;
        let (origin, context) = (EventOrigin::Local, Context::new());
        let event = Event::new(NUKI_EVENT.to_owned(), data, origin, context);
        self.home.bus().fire(event);
        Ok(())
    }

    /// Nobody knows how the lock `id` is, as far as `source` can say. Without
    /// an `id` that is all `source` speaks for.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hide(&mut self, source: Source, id: Option<NukiId>) -> Result<(), Refused> {
        let places = self.places.iter_mut();
        for (_, place) in places.filter(|(place_id, place)| {
            place.source == source && id.is_none_or(|id| id == **place_id)
        }) {
            place.report.is_there = false;
            place.story.is_lost();
            place.show(&self.home, &self.looks, false)?;
        }
        Ok(())
    }

    /// What the home knows of the lock `id` from before.
    pub fn remembers(&self, id: NukiId) -> Option<Remembered> {
        let identifier = (PLATFORM.to_owned(), id.to_string());
        let devices = self.home.devices().list().into_iter();
        let mut devices = devices.filter(|device| device.identifiers.contains(&identifier));
        let device = devices.next()?;
        let (kind, model) = codes::known_model(device.model.as_deref()?)?;
        Some(Remembered {
            kind,
            model,
            name: device.name,
            firmware: device.sw_version,
        })
    }

    /// The way to the lock whose entity has this unique id.
    ///
    /// # Errors
    /// There is none at the moment.
    pub fn way(&self, unique_id: &str) -> Result<Handle, NotDone> {
        let id = NukiId::from_hex(unique_id);
        let place = id.and_then(|id| self.places.get(&id));
        place
            .map(|place| place.handle.clone())
            .ok_or(NotDone::NotConnected)
    }

    /// Whether there is room for the lock `id`. If not, the log says so once,
    /// with the `name` of the first one that is left out.
    pub fn has_room(&mut self, id: NukiId, name: &str) -> bool {
        let has_room = self.places.len() < MAX_DEVICES || self.places.contains_key(&id);
        if !has_room && !self.is_said_full {
            self.is_said_full = true;
            tracing::warn!(
                target: LOG,
                "your home has room for {MAX_DEVICES} locks, and all of it is taken; `{name}` and \
                 any further one are left out"
            );
        }
        has_room
    }
}

impl Place {
    /// Have the home show the lock as it is. `is_news`: it has said something
    /// that it had not said before.
    fn show(&mut self, home: &Home, looks: &Looks, is_news: bool) -> Result<(), Refused> {
        if is_news {
            self.introduce(home, looks)?;
        }
        let (report, behind) = (&self.report, self.story.behind());
        let rung = self.rung.as_ref();
        let mut has_stopped = false;
        // One that somebody has removed from the home is not shown any more. It
        // is added again when the lock has something new to say.
        self.things.retain(|which, thing| {
            let told = if !which.is_there(report) {
                thing.state = None;
                thing.own.set_available(false)
            } else if let Some(state) = which
                .state(report, behind, looks)
                .or_else(|| Some(bell(rung)))
                .filter(|state| thing.state.as_ref() != Some(state))
            {
                thing.state = Some(state.clone());
                thing.own.report(&state.0, state.1)
            } else {
                Ok(())
            };
            has_stopped |= told == Err(Refused::Stopped);
            told.is_ok()
        });
        if has_stopped {
            Err(Refused::Stopped)
        } else {
            Ok(())
        }
    }

    /// Have the home know the things of the lock.
    fn introduce(&mut self, home: &Home, looks: &Looks) -> Result<(), Refused> {
        // What somebody has removed from the home begins anew.
        self.things.retain(|_, thing| thing.own.id().is_some());
        let known = home.own_entities(PLATFORM);
        for which in Which::ALL {
            // What a lock had once it still has, until somebody removes it. A
            // lock that connects again does not talk about all of it.
            let unique_id = which.unique_id(self.report.id);
            let is_known = known.iter().any(|own| own.unique_id() == unique_id);
            let is_kept = is_known && which.fits(self.report.kind);
            if !is_kept && !which.is_of(&self.report) {
                continue;
            }
            let entity = which.entity(&self.report, looks.language);
            if self
                .things
                .get(&which)
                .is_some_and(|thing| thing.entity == entity)
            {
                continue;
            }
            let control =
                (which == Which::Lock).then(|| Arc::new(self.handle.clone()) as Arc<dyn Control>);
            match home.add(entity.clone(), control) {
                Ok(own) => {
                    let state = self.things.remove(&which).and_then(|thing| thing.state);
                    self.things.insert(which, Thing { own, entity, state });
                }
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(error) => {
                    let name = one_line(&entity.name).unwrap_or_default();
                    tracing::error!(
                        target: LOG,
                        "`{name}` is left out: {error} — start your home again, and update it if \
                         that does not help"
                    );
                }
            }
        }
        Ok(())
    }
}

/// The state and the attributes of a bell that somebody has rung at `rung`.
fn bell(rung: Option<&String>) -> (String, Attributes) {
    let kind = rung.map(|_| RING);
    let attributes = [
        ("device_class".to_owned(), json!("doorbell")),
        ("event_types".to_owned(), json!([RING])),
        ("event_type".to_owned(), json!(kind)),
    ];
    let state = rung.map_or("unknown", String::as_str);
    (state.to_owned(), Attributes::from(attributes))
}

/// A moment as the state of an event has it.
fn moment(now: OffsetDateTime) -> String {
    let form = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]+00:00"
    );
    let now = now.to_offset(time::UtcOffset::UTC);
    now.format(form).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn a_moment_is_written_as_home_assistant_does() {
        let now = datetime!(2026-12-23 22:00:00.125 +1);
        assert_eq!(moment(now), "2026-12-23T21:00:00.125+00:00");
    }

    #[test]
    fn a_connection_of_its_own_goes_first() {
        assert!(Source::Itself < Source::Bridge(0));
        assert!(Source::Bridge(0) < Source::Bridge(1));
    }
}
