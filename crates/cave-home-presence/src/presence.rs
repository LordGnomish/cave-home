// SPDX-License-Identifier: Apache-2.0
//! From the start to the stop: what is in the home, and what changes it.
//!
//! Everything here is done in the turn of the home (`EventBus::in_turn`), so
//! one thing after the other and in order with all other changes. What is known
//! has a lock of its own, which nobody holds while the home is told something:
//! the home then calls the listener here.

use crate::config::{Person, Phone, PresenceConfig, Zone};
use crate::find::{KnownZone, passed};
use crate::people::{Reports, Words};
use crate::seen::{Seen, Sightings};
use crate::sun::Sun;
use crate::view::{DEVICE_TRACKER, HOME, PERSON, UNKNOWN, View, ZONE};
use crate::{DEFAULT_CONSIDER_HOME, PresenceError};
use cave_home_automation::automation::places::{EVENT_ZONE_ENTERED, EVENT_ZONE_LEFT};
use cave_home_automation::event_bus::{EVENT_STATE_CHANGED, EVENT_STATE_REPORTED};
use cave_home_automation::place::{Circle, Place};
use cave_home_hub::{Event, EventOrigin, Home, ListenerHandle, NewEntity};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// The platform of the phones that are reported here.
const PLATFORM: &str = "presence";
const SUN: &str = "sun";

/// How long nobody looks at the clock, which somebody may have set.
const LOOK: Duration = Duration::from_secs(60);

/// The part of the home that knows where it is, where the sun stands and who
/// is there. A clone is the same one.
///
/// It is to be stopped before the home ([`stop`](Self::stop)). One that is only
/// dropped ends as well, and leaves what it has shown as it is.
#[derive(Clone)]
pub struct Presence(Arc<Inner>);

struct Inner {
    home: Home,
    /// In the order of their ids.
    zones: Vec<KnownZone>,
    known: Mutex<Known>,
    /// Told when the next look may have to come earlier.
    changed: Arc<Notify>,
    listeners: Mutex<Vec<ListenerHandle>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

/// What is known at the moment, and the first to be forgotten.
struct Known {
    is_running: bool,
    /// `None` in a home without a place.
    sun: Option<(String, Sun)>,
    phones: Vec<KnownPhone>,
    people: Vec<KnownPerson>,
    /// What each zone shows, in the order of `Inner::zones`.
    counts: Vec<View>,
}

struct KnownPhone {
    phone: Phone,
    /// Its id in the home, once it was followed.
    entity_id: Option<String>,
    is_followed: bool,
    reports: Reports,
    shown: View,
}

struct KnownPerson {
    person: Person,
    entity_id: String,
    /// What was reported about them without a device.
    reports: Reports,
    /// What that comes to.
    word: View,
    shown: View,
}

impl fmt::Debug for Presence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Presence").finish_non_exhaustive()
    }
}

impl Presence {
    /// Have `home` know what is in `config`, and keep it up to date.
    ///
    /// Rules are added after this: those by the sun need to know where the home
    /// is. What an earlier start has added and `config` does not have any more
    /// is removed from the home.
    ///
    /// # Errors
    /// Something in `config` makes no sense, the home has stopped, or there is
    /// no Tokio runtime here. Nothing was added then.
    pub fn start(config: PresenceConfig, home: Home) -> Result<Self, PresenceError> {
        config.check()?;
        let runtime = Handle::try_current().map_err(|_| PresenceError::NoRuntime)?;
        let bus = home.bus().clone();
        let mut given = Some((config, home));
        let mut started = Err(PresenceError::Stopped);
        bus.in_turn(&mut || {
            if let Some((config, home)) = given.take() {
                started = Inner::begin(config, home);
            }
        });
        let inner = started?;
        let task = runtime.spawn(keep(Arc::downgrade(&inner), inner.changed.clone()));
        *inner.task.lock() = Some(task);
        Ok(Self(inner))
    }

    /// Somebody has seen `who`: `device_tracker.ayse_phone` for one of the
    /// [phones](PresenceConfig::phones), or `person.ayse` for a person who has
    /// said it with something that is not in the home. The home knows it when
    /// this returns.
    ///
    /// # Errors
    /// [`PresenceError::NotFollowed`]: nobody has switched it on for this
    /// person, and the report is forgotten. There is nobody with this id, or no
    /// such position, or everything has stopped.
    pub fn report(&self, who: &str, seen: Seen) -> Result<(), PresenceError> {
        if let Seen::At {
            latitude,
            longitude,
            accuracy,
        } = seen
        {
            Place::new(latitude, longitude, 0.0)?;
            if !accuracy.is_finite() || accuracy < 0.0 {
                return Err(PresenceError::Accuracy);
            }
        }
        self.0.in_turn(|inner| {
            inner.known.lock().note(who, seen, &inner.home)?;
            inner.show_all();
            inner.changed.notify_one();
            Ok(())
        })
    }

    /// Follow the person `who`, `person.ayse` say, from now on, or do not any
    /// longer. This is for them to decide.
    ///
    /// What is known about somebody who is not followed any more is forgotten at
    /// once, and with it their devices, unless somebody else who is followed has
    /// them as well. They are not at home any more then for the rules that count
    /// who is.
    ///
    /// # Errors
    /// There is nobody with this id, or everything has stopped.
    pub fn follow(&self, who: &str, is_followed: bool) -> Result<(), PresenceError> {
        self.0.in_turn(|inner| {
            let mut known = inner.known.lock();
            let person = known.people.iter_mut().find(|one| one.entity_id == who);
            let person = person.ok_or_else(|| PresenceError::Unknown(who.to_owned()))?;
            person.person.is_followed = is_followed;
            if !is_followed {
                person.reports.sightings.forget();
            }
            drop(known);
            inner.follow_phones()?;
            inner.show_all();
            inner.changed.notify_one();
            Ok(())
        })
    }

    /// Stop, and wait until nothing goes on any more. What was shown is not
    /// available from then on, the home does not know where it is, and everybody
    /// is forgotten. A second stop does nothing.
    pub async fn stop(&self) {
        let task = self.0.task.lock().take();
        if let Some(task) = task {
            task.abort();
            // It says that it was aborted, which is no news.
            let _ = task.await;
        }
        let listeners = std::mem::take(&mut *self.0.listeners.lock());
        drop(listeners);
        // In a home that has stopped there is nothing to be done.
        let _ = self.0.in_turn(|inner| {
            inner.end();
            Ok(())
        });
    }
}

/// Look at the sun, the phones and the clock, for as long as somebody has the
/// presence.
async fn keep(presence: Weak<Inner>, changed: Arc<Notify>) {
    loop {
        // Held only for the look: whoever drops the presence ends this.
        let pause = presence.upgrade().and_then(|inner| {
            let pause = inner.in_turn(|inner| Ok(inner.look())).ok()?;
            Some(inner.home.clock().sleep(pause))
        });
        let Some(pause) = pause else { return };
        tokio::select! {
            () = pause => {}
            () = changed.notified() => {}
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(task) = self.task.get_mut().take() {
            task.abort();
        }
    }
}

impl Inner {
    /// Does `step` when it is its turn, unless this part or the home has
    /// stopped.
    fn in_turn<T>(
        &self,
        step: impl FnOnce(&Self) -> Result<T, PresenceError>,
    ) -> Result<T, PresenceError> {
        let mut step = Some(step);
        let mut done = Err(PresenceError::Stopped);
        self.home.bus().in_turn(&mut || {
            // Not held in the step.
            let is_running = self.known.lock().is_running;
            if let Some(step) = step.take().filter(|_| is_running) {
                done = step(self);
            }
        });
        done
    }

    /// Bring everything in `config` into `home`.
    fn begin(config: PresenceConfig, home: Home) -> Result<Arc<Self>, PresenceError> {
        if config.place.is_none() {
            tracing::warn!(
                target: "cave_home_presence",
                "your home does not know where it is — give it its latitude and longitude, or it \
                 cannot tell when the sun sets, and not by a position who is at home"
            );
        }
        remove_others(&home, &config)?;
        home.clock().set_place(config.place);
        let sun = match config.place {
            Some(place) => {
                let id = add(&home, (SUN, SUN), SUN, "Sun")?;
                let sun = Sun::new(place, home.clock().now());
                show(&home, &id, &sun.view())?;
                Some((id, sun))
            }
            None => None,
        };
        let zones = add_zones(&home, &config)?;
        let heard = home.clock().now();
        let reports = |consider_home| Reports {
            sightings: Sightings::new(consider_home),
            heard,
        };
        let phones = config.phones.into_iter().map(|phone| KnownPhone {
            entity_id: None,
            is_followed: false,
            reports: reports(phone.consider_home),
            shown: View::new(UNKNOWN),
            phone,
        });
        let phones = phones.collect();
        let mut people = Vec::new();
        for person in config.people {
            people.push(KnownPerson {
                entity_id: add(&home, (PERSON, PERSON), &person.id, &person.name)?,
                reports: reports(DEFAULT_CONSIDER_HOME),
                word: View::new(UNKNOWN),
                shown: View::new(""),
                person,
            });
        }
        let inner = Arc::new(Self {
            home,
            known: Mutex::new(Known {
                is_running: true,
                sun,
                phones,
                people,
                counts: vec![View::new(""); zones.len()],
            }),
            zones,
            changed: Arc::default(),
            listeners: Mutex::default(),
            task: Mutex::default(),
        });
        inner.follow_phones()?;
        inner.show_all();
        let bus = inner.home.bus();
        let listeners = [EVENT_STATE_CHANGED, EVENT_STATE_REPORTED].map(|event_type| {
            let inner = Arc::downgrade(&inner);
            let listen = move |event: &Event| {
                if let Some(inner) = inner.upgrade() {
                    inner.hear(event);
                }
            };
            bus.async_listen_dyn(event_type, Arc::new(listen))
        });
        inner.listeners.lock().extend(listeners);
        Ok(inner)
    }

    /// Something in the home has a state, or has it still.
    ///
    /// The rules hear of it after this, because they were added later. So they
    /// find the person at home whose phone has come into the network, and the
    /// zone with one more in it.
    fn hear(&self, event: &Event) {
        let Some(entity_id) = event.data.get("entity_id").and_then(Value::as_str) else {
            return;
        };
        let is_change = event.event_type == EVENT_STATE_CHANGED;
        let known = self.known.lock();
        let is_running = known.is_running;
        let is_device = is_running && known.is_device(entity_id);
        drop(known);
        if is_device {
            self.show_people();
        }
        if is_change && is_running && entity_id.starts_with("person.") {
            self.show_zones();
        }
        if is_change {
            let state = |name: &str| event.data.get(name).unwrap_or(&Value::Null);
            for (zone, is_there) in passed(&self.zones, state("old_state"), state("new_state")) {
                let event_type = if is_there {
                    EVENT_ZONE_ENTERED
                } else {
                    EVENT_ZONE_LEFT
                };
                let data = json!({ "entity_id": entity_id, "zone": zone });
                let context = event.context.clone();
                let bus = self.home.bus();
                bus.fire_parts(event_type, data, EventOrigin::Local, context);
            }
        }
    }

    /// See what time it is, and show what has changed with it. Returns how long
    /// nothing changes by itself.
    fn look(&self) -> Duration {
        let clock = self.home.clock();
        let now = clock.now();
        let mut known = self.known.lock();
        let mut pause = LOOK;
        let mut shown = None;
        if let Some((id, sun)) = &mut known.sun {
            if sun.look(now) {
                shown = Some((id.clone(), sun.view()));
            }
            let left = Duration::try_from(sun.next_look() - now);
            pause = pause.min(left.unwrap_or_default());
        }
        drop(known);
        if let Some((id, view)) = shown {
            self.show(&id, &view);
        }
        self.show_all();
        let left = self.known.lock().left(clock.running());
        left.map_or(pause, |left| left.min(pause))
    }

    /// Add the phones of those who are followed to the home, and forget the
    /// others.
    fn follow_phones(&self) -> Result<(), PresenceError> {
        let mut known = self.known.lock();
        let followed: BTreeSet<String> = known
            .people
            .iter()
            .filter(|person| person.person.is_followed)
            .flat_map(|person| person.person.devices.iter().cloned())
            .collect();
        let mut added = Vec::new();
        let mut gone = Vec::new();
        for (index, phone) in known.phones.iter_mut().enumerate() {
            let is_followed = followed.contains(&phone.device());
            if is_followed && !phone.is_followed {
                added.push((index, phone.phone.clone()));
            } else if !is_followed && phone.is_followed {
                phone.reports.sightings.forget();
                phone.shown = View::new(UNKNOWN);
                gone.extend(phone.entity_id.clone());
            }
            phone.is_followed = is_followed;
        }
        drop(known);
        for id in gone {
            self.home.set_available(&id, false)?;
        }
        for (index, phone) in added {
            let platform = (PLATFORM, DEVICE_TRACKER);
            let id = add(&self.home, platform, &phone.id, &phone.name)?;
            show(&self.home, &id, &View::new(UNKNOWN))?;
            self.known.lock().phones[index].entity_id = Some(id);
        }
        Ok(())
    }

    /// Show what has changed about the phones, the people and the zones.
    ///
    /// One after the other, each with what follows from it: a rule that hears of
    /// the first phone does not find something that is still to come.
    fn show_all(&self) {
        let count = self.known.lock().phones.len();
        for index in 0..count {
            // Not in the condition, where the lock would be held to its end.
            let change = self.known.lock().change_of_phone(index, self);
            if let Some((id, view)) = change {
                self.show(&id, &view);
            }
        }
        self.show_people();
        self.show_zones();
    }

    fn show_people(&self) {
        let count = self.known.lock().people.len();
        for index in 0..count {
            let change = self.known.lock().change_of_person(index, self);
            if let Some((id, view)) = change {
                self.show(&id, &view);
            }
        }
    }

    fn show_zones(&self) {
        let people = self.home.states().all(Some(PERSON));
        let people: Vec<(&str, &str)> = people
            .iter()
            .map(|person| (person.entity_id.as_str(), person.state.as_str()))
            .collect();
        for (index, zone) in self.zones.iter().enumerate() {
            let view = zone.view(&people);
            let mut known = self.known.lock();
            let is_news = known.counts[index] != view;
            if is_news {
                known.counts[index] = view.clone();
            }
            drop(known);
            if is_news {
                self.show(&zone.entity_id, &view);
            }
        }
    }

    /// A home that has stopped takes nothing any more, and that is all that can
    /// go wrong.
    fn show(&self, entity_id: &str, view: &View) {
        let _ = show(&self.home, entity_id, view);
    }

    fn end(&self) {
        let mut known = self.known.lock();
        known.is_running = false;
        let sun = known.sun.take().map(|(id, _)| id);
        let phones = std::mem::take(&mut known.phones);
        let people = std::mem::take(&mut known.people);
        drop(known);
        let phones = phones.into_iter().filter(|phone| phone.is_followed);
        let phones = phones.filter_map(|phone| phone.entity_id);
        let people = people.into_iter().map(|person| person.entity_id);
        let zones = self.zones.iter().map(|zone| zone.entity_id.clone());
        for id in sun.into_iter().chain(phones).chain(people).chain(zones) {
            let _ = self.home.set_available(&id, false);
        }
        self.home.clock().set_place(None);
    }
}

impl KnownPhone {
    /// Its id as a person has it in [`Person::devices`].
    fn device(&self) -> String {
        format!("{DEVICE_TRACKER}.{}", self.phone.id)
    }

    fn is(&self, who: &str) -> bool {
        self.entity_id.as_deref() == Some(who) || self.device() == who
    }
}

impl Known {
    /// Whether `entity_id` belongs to somebody who is followed.
    fn is_device(&self, entity_id: &str) -> bool {
        let phone = self.phones.iter().find(|phone| phone.is(entity_id));
        let device = phone.map(KnownPhone::device);
        let device = device.as_deref().unwrap_or(entity_id);
        let mut followed = self.people.iter().filter(|one| one.person.is_followed);
        followed.any(|one| one.person.devices.iter().any(|id| id == device))
    }

    /// How long it is until the first of those who were in the network counts as
    /// gone, if nobody sees them.
    fn left(&self, running: Duration) -> Option<Duration> {
        let phones = self.phones.iter().map(|phone| &phone.reports);
        let reports = phones.chain(self.people.iter().map(|person| &person.reports));
        let left = reports.filter_map(|reports| reports.sightings.left(running));
        left.min()
    }

    /// Note the report `seen` about `who`.
    fn note(&mut self, who: &str, seen: Seen, home: &Home) -> Result<(), PresenceError> {
        let phone = self.phones.iter_mut().find(|phone| phone.is(who));
        let phone = phone.map(|phone| (phone.is_followed, &mut phone.reports));
        let person = self.people.iter_mut().find(|one| one.entity_id == who);
        let person = person.map(|one| (one.person.is_followed, &mut one.reports));
        let (is_followed, reports) = phone
            .or(person)
            .ok_or_else(|| PresenceError::Unknown(who.to_owned()))?;
        if !is_followed {
            return Err(PresenceError::NotFollowed(who.to_owned()));
        }
        reports.sightings.note(seen, home.clock().running());
        if matches!(seen, Seen::At { .. }) {
            reports.heard = home.clock().now();
        }
        Ok(())
    }

    /// The view of a phone and its id, if the home shows another one. From now
    /// on it is what the home shows.
    fn change_of_phone(&mut self, index: usize, inner: &Inner) -> Option<(String, View)> {
        let clock = inner.home.clock();
        let phone = self.phones.get_mut(index)?;
        let view = phone.reports.view(clock.running(), &inner.zones);
        if !phone.is_followed || view == phone.shown {
            return None;
        }
        phone.reports.heard = clock.now();
        phone.shown = view.clone();
        Some((phone.entity_id.clone()?, view))
    }

    /// The same for a person.
    fn change_of_person(&mut self, index: usize, inner: &Inner) -> Option<(String, View)> {
        let clock = inner.home.clock();
        let person = self.people.get_mut(index)?;
        let view = if person.person.is_followed {
            let word = person.reports.view(clock.running(), &inner.zones);
            if word != person.word {
                person.reports.heard = clock.now();
                person.word = word;
            }
            let mut words = Words::default();
            words.hear(None, &person.word, person.reports.heard);
            let mut devices = Vec::new();
            for device in &person.person.devices {
                let phone = self.phones.iter().find(|phone| phone.is(device));
                let id = phone.and_then(|phone| phone.entity_id.as_deref());
                let id = id.unwrap_or(device);
                if let Some(phone) = phone {
                    words.hear(Some(id), &phone.shown, phone.reports.heard);
                } else if let Some(state) = inner.home.states().get(id) {
                    words.hear_state(state);
                }
                devices.push(id.to_owned());
            }
            words.person(&inner.zones).with("device_trackers", devices)
        } else {
            View::new(UNKNOWN)
        };
        let id = person.person.id.as_str();
        let view = view.with("id", id).with("editable", false);
        if view == person.shown {
            return None;
        }
        person.shown = view.clone();
        Some((person.entity_id.clone(), view))
    }
}

fn show(home: &Home, entity_id: &str, view: &View) -> Result<(), PresenceError> {
    Ok(home.report(entity_id, &view.state, view.attributes.clone())?)
}

/// Add something that is `domain.<id>` in the home and called `name`.
///
/// The home makes the id of an entity from its name, and keeps it when the name
/// changes. So something new comes in under its id first.
fn add(
    home: &Home,
    (platform, domain): (&str, &str),
    id: &str,
    name: &str,
) -> Result<String, PresenceError> {
    let entity = |name: &str| NewEntity {
        platform: platform.to_owned(),
        unique_id: id.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    };
    let is_known =
        home.entities().list().iter().any(|entry| {
            entry.platform == platform && entry.domain == domain && entry.unique_id == id
        });
    if !is_known {
        home.add_entity(entity(id), None)?;
    }
    Ok(home.add_entity(entity(name), None)?)
}

/// What the zones in `config` are told from each other by: their names, with a
/// number behind the second one of a name.
fn zone_ids(config: &PresenceConfig) -> Vec<String> {
    let mut taken = BTreeSet::new();
    let ids = config.zones.iter().map(|zone| {
        let name = zone.name.trim();
        let name = if name.eq_ignore_ascii_case(HOME) {
            HOME
        } else {
            name
        };
        let numbered = (2..).map(|number| format!("{name} {number}"));
        let mut names = std::iter::once(name.to_owned()).chain(numbered);
        names
            .find(|name| taken.insert(name.clone()))
            .unwrap_or_default()
    });
    ids.collect()
}

fn add_zones(home: &Home, config: &PresenceConfig) -> Result<Vec<KnownZone>, PresenceError> {
    let mut zones = Vec::new();
    for (zone, id) in config.zones.iter().zip(zone_ids(config)) {
        let is_home = id == HOME;
        zones.push(add_zone(home, zone, &id, is_home)?);
    }
    if !zones.iter().any(|zone| zone.is_home) {
        let circle = config.place.map(|place| Circle {
            latitude: place.latitude(),
            longitude: place.longitude(),
            radius: config.radius,
        });
        zones.push(KnownZone {
            entity_id: add(home, (ZONE, ZONE), HOME, "Home")?,
            name: "Home".to_owned(),
            is_home: true,
            is_passive: false,
            radius: config.radius,
            circle,
        });
    }
    zones.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
    Ok(zones)
}

fn add_zone(home: &Home, zone: &Zone, id: &str, is_home: bool) -> Result<KnownZone, PresenceError> {
    let name = zone.name.trim();
    Ok(KnownZone {
        entity_id: add(home, (ZONE, ZONE), id, name)?,
        name: name.to_owned(),
        is_home,
        is_passive: zone.is_passive,
        radius: zone.circle.radius,
        circle: Some(zone.circle),
    })
}

/// Remove what an earlier start has added and `config` does not have.
fn remove_others(home: &Home, config: &PresenceConfig) -> Result<(), PresenceError> {
    let phones: Vec<&str> = config.phones.iter().map(|phone| &*phone.id).collect();
    let people: Vec<&str> = config.people.iter().map(|person| &*person.id).collect();
    let zones = zone_ids(config);
    let mut zones: Vec<&str> = zones.iter().map(String::as_str).collect();
    zones.push(HOME);
    for entry in home.entities().list() {
        let ids = match (entry.platform.as_str(), entry.domain.as_str()) {
            (PLATFORM, DEVICE_TRACKER) => &phones,
            (PERSON, PERSON) => &people,
            (ZONE, ZONE) => &zones,
            _ => continue,
        };
        if !ids.contains(&entry.unique_id.as_str()) {
            home.remove_entity(&entry.entity_id)?;
        }
    }
    Ok(())
}
