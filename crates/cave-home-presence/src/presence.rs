// SPDX-License-Identifier: Apache-2.0
//! From the start to the stop: what is in the home, and what changes it.
//!
//! Everything here is done in the turn of the home (`EventBus::in_turn`), so
//! one thing after the other and in order with all other changes. What is known
//! has a lock of its own, which nobody holds while the home is told something:
//! the home then calls the listener here.

use crate::config::{Person, Phone, PresenceConfig, Zone};
use crate::find::{KnownZone, Somebody, by_state, passed, zones_of};
use crate::people::{Words, view};
use crate::seen::{Heard, Seen, Sightings, heard};
use crate::sun::Sun;
use crate::view::{DEVICE_TRACKER, HOME, PERSON, UNAVAILABLE, UNKNOWN, View, ZONE, in_zones};
use crate::{DEFAULT_CONSIDER_HOME, PresenceError};
use cave_home_automation::automation::places::{EVENT_ZONE_ENTERED, EVENT_ZONE_LEFT};
use cave_home_automation::event_bus::EVENT_STATE_CHANGED;
use cave_home_automation::place::{Circle, Place};
use cave_home_hub::{
    Attributes, Event, EventOrigin, Home, ListenerHandle, NewEntity, Refused, State,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// The platform of the phones that are reported here.
const PLATFORM: &str = "presence";
const SUN: &str = "sun";

/// Nobody sends this event. Whoever listens to it on the bus of a home is the
/// presence of that home, of which there is one.
const MARK: &str = "cave_home_presence";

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
    known: Mutex<Known>,
    /// Told when the next look may have to come earlier.
    changed: Arc<Notify>,
    listeners: Mutex<Vec<ListenerHandle>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

/// What is known at the moment, and the first to be forgotten.
#[derive(Default)]
struct Known {
    is_running: bool,
    /// The settings are changing. Nobody moves with them.
    is_changing: bool,
    /// The people in the home are not those of `people` for the moment, and
    /// nobody counts them.
    is_moving: bool,
    /// In the order of their ids.
    zones: Arc<[KnownZone]>,
    /// `None` in a home without a place.
    sun: Option<(String, Sun)>,
    phones: Vec<KnownPhone>,
    people: Vec<KnownPerson>,
    /// What each of `zones` shows.
    counts: Vec<View>,
    /// When something new was heard of the devices that other adapters show, by
    /// their ids: only those of people who are followed.
    news: HashMap<String, News>,
    /// The zones in which those were seen last of whom nobody knows at the moment
    /// where they are, by their ids.
    last_seen: HashMap<String, BTreeSet<String>>,
}

/// The last thing a device has said, and when.
struct News {
    said: (String, Attributes),
    heard: Heard,
}

struct KnownPhone {
    phone: Phone,
    /// Its id in the home, once it was followed.
    entity_id: Option<String>,
    is_followed: bool,
    sightings: Sightings,
    shown: View,
}

struct KnownPerson {
    person: Person,
    entity_id: String,
    /// What was reported about them without a device.
    sightings: Sightings,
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
    /// Everybody is `unknown` until something is reported about them. So whoever
    /// leaves before that does so unseen: a rule with `trigger: zone` and `leave`
    /// needs a place to leave from. Other
    /// settings for a home that runs are given with [`change`](Self::change),
    /// which forgets nobody.
    ///
    /// # Errors
    /// Something in `config` makes no sense, there is one in this home already
    /// that has not stopped, the home has stopped, or there is no Tokio runtime
    /// here. Nothing was added then.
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

    /// Go by the settings in `config` from now on, while the home runs.
    ///
    /// Whoever is at home because their phone is in the network stays at home:
    /// nobody comes or leaves for the rules because of this, unless their person
    /// or their device is not there any more. Whoever is somewhere by a position is
    /// looked for on the new map: if the home or a zone has moved, or has another
    /// size, their state can be another one, and so can the number in `zone.home`,
    /// and the rules by these hear of it. `trigger: zone` does not. Whoever counts
    /// as gone stays gone until they are seen, also if their phone may sleep for
    /// longer from now on.
    ///
    /// Whether somebody is followed is what `config` says,
    /// whatever [`follow`](Self::follow) has said before, and who is not
    /// followed in it is forgotten.
    ///
    /// # Errors
    /// Something in `config` makes no sense, and nothing has changed; or
    /// everything has stopped.
    pub fn change(&self, config: PresenceConfig) -> Result<(), PresenceError> {
        config.check()?;
        self.0.in_turn(|inner| inner.apply(config))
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
    /// This is not saved: after the next start the settings count again. Whoever
    /// asks somebody has to write the answer into them.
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
                person.sightings.forget();
            }
            drop(known);
            inner.follow_phones()?;
            inner.known.lock().know_devices(&inner.home);
            inner.show_all();
            inner.changed.notify_one();
            Ok(())
        })
    }

    /// Stop, and wait until nothing goes on any more. What was shown is not
    /// available from then on, the home does not know where it is, and everybody
    /// is forgotten. A second stop does nothing.
    ///
    /// This is for the end of the home. With a start behind it, for new settings,
    /// everybody would leave and come home for the rules: use
    /// [`change`](Self::change) for that.
    pub async fn stop(&self) {
        let task = self.0.task.lock().take();
        if let Some(task) = task {
            task.abort();
            // It says that it was aborted, which is no news.
            let _ = task.await;
        }
        // In a home that has stopped there is nothing else to be done.
        let _ = self.0.in_turn(|inner| {
            inner.end();
            Ok(())
        });
        self.0.stop_listening();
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

    /// Look after `home` with the settings `config`.
    fn begin(config: PresenceConfig, home: Home) -> Result<Arc<Self>, PresenceError> {
        let bus = home.bus().clone();
        let is_there = |(event_type, _): &(String, usize)| event_type == MARK;
        if bus.async_listeners().iter().any(is_there) {
            return Err(PresenceError::AlreadyThere);
        }
        let inner = Arc::new(Self {
            home,
            known: Mutex::new(Known {
                is_running: true,
                ..Known::default()
            }),
            changed: Arc::default(),
            listeners: Mutex::default(),
            task: Mutex::default(),
        });
        if let Err(error) = inner.apply(config) {
            inner.end();
            return Err(error);
        }
        let weak = Arc::downgrade(&inner);
        let listen = move |event: &Event| {
            if let Some(inner) = weak.upgrade() {
                inner.hear(event);
            }
        };
        inner.listeners.lock().extend([
            bus.async_listen_dyn(EVENT_STATE_CHANGED, Arc::new(listen)),
            bus.async_listen_dyn(MARK, Arc::new(|_| {})),
        ]);
        Ok(inner)
    }

    fn stop_listening(&self) {
        let listeners = std::mem::take(&mut *self.listeners.lock());
        drop(listeners);
    }

    /// Bring everything in `config` into the home, with what is known about
    /// those who are there already.
    fn apply(&self, config: PresenceConfig) -> Result<(), PresenceError> {
        if config.place.is_none() {
            tracing::warn!(
                target: "cave_home_presence",
                "your home does not know where it is — give it its latitude and longitude, or it \
                 cannot tell when the sun sets, and not by a position who is at home"
            );
        }
        let is_changing = |is_changing| {
            let mut known = self.known.lock();
            known.is_changing = is_changing;
            known.is_moving = is_changing;
        };
        is_changing(true);
        let done = self.take_over(config);
        is_changing(false);
        self.changed.notify_one();
        done
    }

    fn take_over(&self, config: PresenceConfig) -> Result<(), PresenceError> {
        let home = &self.home;
        remove_others(home, &config)?;
        home.clock().set_place(config.place);
        let before = self.known.lock().sun.take();
        let sun = match (config.place, before) {
            (Some(place), _) => {
                let id = add(home, (SUN, SUN), SUN, "Sun")?;
                let sun = Sun::new(place, home.clock().now());
                show(home, &id, &sun.view())?;
                Some((id, sun))
            }
            (None, Some((id, _))) => {
                self.hide(&id)?;
                None
            }
            (None, None) => None,
        };
        let zones: Arc<[KnownZone]> = add_zones(home, &config)?.into();
        let mut people = Vec::new();
        for person in config.people {
            let entity_id = add(home, (PERSON, PERSON), &person.id, &person.name)?;
            people.push((entity_id, person));
        }

        let running = home.clock().running();
        let mut renamed = BTreeSet::new();
        let mut known = self.known.lock();
        known.sun = sun;
        let shown: HashMap<&String, &View> = known
            .zones
            .iter()
            .map(|zone| &zone.entity_id)
            .zip(&known.counts)
            .collect();
        let counts = zones.iter().map(|zone| {
            let shown = shown.get(&zone.entity_id).copied().cloned();
            shown.unwrap_or_else(|| View::new(""))
        });
        known.counts = counts.collect();
        known.zones = zones;
        let mut before = std::mem::take(&mut known.phones);
        let phones = config.phones.into_iter().map(|phone| {
            let there = before.iter().position(|one| one.phone.id == phone.id);
            let mut one = there.map_or_else(
                || KnownPhone::new(&phone),
                |index| before.swap_remove(index),
            );
            one.sightings.may_sleep_for(phone.consider_home, running);
            if one.phone.name != phone.name {
                renamed.insert(phone.id.clone());
            }
            one.phone = phone;
            one
        });
        known.phones = phones.collect();
        let mut before = std::mem::take(&mut known.people);
        let people = people.into_iter().map(|(entity_id, person)| {
            let there = before.iter().position(|one| one.person.id == person.id);
            let there = there.map(|index| before.swap_remove(index));
            let (sightings, shown) = there.map_or_else(
                || (Sightings::new(DEFAULT_CONSIDER_HOME), View::new("")),
                |one| (one.sightings, one.shown),
            );
            let mut one = KnownPerson {
                person,
                entity_id,
                sightings,
                shown,
            };
            if !one.person.is_followed {
                one.sightings.forget();
            }
            one
        });
        known.people = people.collect();
        known.is_moving = false;
        drop(known);
        self.follow_phones()?;
        self.rename_phones(&renamed)?;
        self.known.lock().know_devices(&self.home);
        self.show_all();
        Ok(())
    }

    /// Something in the home has another state than before.
    ///
    /// The rules hear of it after this, because they were added later. So they
    /// find the person at home whose phone has come into the network, and the
    /// zone with one more in it.
    fn hear(&self, event: &Event) {
        let Some(entity_id) = event.data.get("entity_id").and_then(Value::as_str) else {
            return;
        };
        let state = |name: &str| event.data.get(name).unwrap_or(&Value::Null);
        let (old, new) = (state("old_state"), state("new_state"));
        let mut known = self.known.lock();
        if !known.is_running {
            return;
        }
        let is_device = known.is_device(entity_id);
        if is_device {
            let state = self.home.states().get(entity_id);
            known.hear(entity_id, state, heard(self.home.clock().running()));
        }
        let is_one_of = |domain: &str| {
            let name = entity_id.strip_prefix(domain);
            name.is_some_and(|name| name.starts_with('.'))
        };
        // A zone has a position as well, and goes nowhere.
        let mut passed = if is_one_of(ZONE) {
            Vec::new()
        } else {
            known.passed(entity_id, old, new)
        };
        if known.is_changing {
            passed.clear();
        }
        drop(known);
        if is_device {
            self.show_people();
        }
        if is_one_of(PERSON) || is_one_of(DEVICE_TRACKER) {
            self.show_zones();
        }
        for (zone, is_there) in passed {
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
                phone.sightings.forget();
                phone.shown = View::new(UNKNOWN);
                gone.extend(phone.entity_id.clone());
            }
            phone.is_followed = is_followed;
        }
        drop(known);
        for id in gone {
            self.hide(&id)?;
        }
        for (index, phone) in added {
            let platform = (PLATFORM, DEVICE_TRACKER);
            let id = add(&self.home, platform, &phone.id, &phone.name)?;
            show(&self.home, &id, &View::new(UNKNOWN))?;
            self.known.lock().phones[index].entity_id = Some(id);
        }
        Ok(())
    }

    /// Tell the home the names of the phones `ids`, those of them that it has.
    fn rename_phones(&self, ids: &BTreeSet<String>) -> Result<(), PresenceError> {
        let known = self.known.lock();
        let phones = known.phones.iter();
        let phones = phones.filter(|one| one.is_followed && ids.contains(&one.phone.id));
        let phones: Vec<Phone> = phones.map(|one| one.phone.clone()).collect();
        drop(known);
        for phone in phones {
            let platform = (PLATFORM, DEVICE_TRACKER);
            add(&self.home, platform, &phone.id, &phone.name)?;
        }
        Ok(())
    }

    /// Have the home show nothing of `entity_id` any more. Somebody may have taken
    /// it out of the home, and then there is nothing to hide, and no reason to
    /// leave the others.
    fn hide(&self, entity_id: &str) -> Result<(), PresenceError> {
        match self.home.set_available(entity_id, false) {
            Err(Refused::Stopped) => Err(PresenceError::Stopped),
            _ => Ok(()),
        }
    }

    /// Show what has changed about the phones, the people and the zones.
    ///
    /// One after the other, each with what follows from it: a rule that hears of
    /// the first phone does not find something that is still to come.
    fn show_all(&self) {
        let count = self.known.lock().phones.len();
        for index in 0..count {
            // Not in the condition, where the lock would be held to its end.
            let change = self.known.lock().change_of_phone(index, &self.home);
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
            let change = self.known.lock().change_of_person(index, &self.home);
            if let Some((id, view)) = change {
                self.show(&id, &view);
            }
        }
    }

    fn show_zones(&self) {
        let [people, devices] =
            [PERSON, DEVICE_TRACKER].map(|domain| self.home.states().all(Some(domain)));
        let known = self.known.lock();
        if known.is_moving {
            return;
        }
        let is_followed = |id: &str| {
            let person = known.people.iter().find(|one| one.entity_id == id);
            person.is_none_or(|one| one.person.is_followed)
        };
        let zones = known.zones.clone();
        let somebody = |state: State| {
            let in_zones = in_zones(&state.attributes);
            Somebody {
                is_followed: is_followed(&state.entity_id),
                // Some adapters say no more than that a device is at home.
                in_zones: in_zones.unwrap_or_else(|| by_state(&zones, &state.state)),
                entity_id: state.entity_id,
                state: state.state,
            }
        };
        let people: Vec<Somebody> = people.into_iter().map(somebody).collect();
        let devices: Vec<Somebody> = devices.into_iter().map(somebody).collect();
        drop(known);
        for (index, zone) in zones.iter().enumerate() {
            let view = zone.view(&people, &devices);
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
        let zones = known.zones.clone();
        known.news.clear();
        known.last_seen.clear();
        drop(known);
        self.stop_listening();
        let phones = phones.into_iter().filter(|phone| phone.is_followed);
        let phones = phones.filter_map(|phone| phone.entity_id);
        let people = people.into_iter().map(|person| person.entity_id);
        let zones = zones.iter().map(|zone| zone.entity_id.clone());
        for id in sun.into_iter().chain(phones).chain(people).chain(zones) {
            let _ = self.home.set_available(&id, false);
        }
        self.home.clock().set_place(None);
    }
}

impl KnownPhone {
    fn new(phone: &Phone) -> Self {
        Self {
            phone: phone.clone(),
            entity_id: None,
            is_followed: false,
            sightings: Sightings::new(phone.consider_home),
            shown: View::new(UNKNOWN),
        }
    }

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
        let phones = self.phones.iter().map(|phone| &phone.sightings);
        let all = phones.chain(self.people.iter().map(|person| &person.sightings));
        all.filter_map(|sightings| sightings.left(running)).min()
    }

    /// The ids of the zones that `entity_id` has come into and gone out of, when its
    /// state `old` has become `new`.
    ///
    /// While nobody knows where it is, because a router does not answer say, it
    /// counts as being where it was seen last. After a start that is nowhere: it may
    /// have been in a zone all the time, and has come into none.
    fn passed(&mut self, entity_id: &str, old: &Value, new: &Value) -> Vec<(String, bool)> {
        let from = zones_of(&self.zones, entity_id, old);
        let from = from.or_else(|| self.last_seen.remove(entity_id));
        match (from, zones_of(&self.zones, entity_id, new)) {
            (Some(from), Some(to)) => return passed(&self.zones, &from, &to),
            (Some(from), None) if !old.is_null() && self.may_be_kept(entity_id) => {
                self.last_seen.insert(entity_id.to_owned(), from);
            }
            _ => {}
        }
        Vec::new()
    }

    /// Whether the home may keep where `entity_id` was seen last: not of a person
    /// who is not followed, and not of a device that only such people have.
    fn may_be_kept(&self, entity_id: &str) -> bool {
        if let Some(person) = self.people.iter().find(|one| one.entity_id == entity_id) {
            return person.person.is_followed;
        }
        let is_a_phone = self.phones.iter().any(|phone| phone.is(entity_id));
        let is_of = |one: &KnownPerson| one.person.devices.iter().any(|id| id == entity_id);
        self.is_device(entity_id) || !(is_a_phone || self.people.iter().any(is_of))
    }

    /// Know since when the devices that other adapters show say what they say,
    /// and forget it about those of nobody who is followed.
    fn know_devices(&mut self, home: &Home) {
        let mut last_seen = std::mem::take(&mut self.last_seen);
        last_seen.retain(|id, _| self.may_be_kept(id));
        self.last_seen = last_seen;
        let clock = home.clock();
        let (now, running) = (clock.now(), heard(clock.running()));
        let followed = self.people.iter().filter(|one| one.person.is_followed);
        let devices = followed.flat_map(|one| &one.person.devices);
        let phones = &self.phones;
        let devices: BTreeSet<&String> = devices
            .filter(|device| !phones.iter().any(|phone| phone.is(device)))
            .collect();
        self.news.retain(|device, _| devices.contains(device));
        for device in devices {
            if self.news.contains_key(device) {
                continue;
            }
            let Some(state) = home.states().get(device) else {
                continue;
            };
            // Not later than now, also if somebody has set the clock back since.
            let heard = (running - (now - state.last_updated)).min(running);
            if let Some(said) = said(state) {
                self.news.insert(device.clone(), News { said, heard });
            }
        }
    }

    /// The device `id` has this state `now`, or none if it was taken out of the
    /// home: then what it has said is forgotten.
    ///
    /// It is only news if it is something else than it has said last. An adapter
    /// that asks its device every minute gets the same answer until there is
    /// some, and so does one that has not reached it for a while. In Home
    /// Assistant every report of a position counts, and the device that is asked
    /// most often has the last word about where somebody is.
    fn hear(&mut self, id: &str, state: Option<State>, now: Heard) {
        let Some(state) = state else {
            self.news.remove(id);
            return;
        };
        let Some(said) = said(state) else { return };
        if self.news.get(id).is_none_or(|news| news.said != said) {
            self.news.insert(id.to_owned(), News { said, heard: now });
        }
    }

    /// Note the report `seen` about `who`.
    fn note(&mut self, who: &str, seen: Seen, home: &Home) -> Result<(), PresenceError> {
        let phone = self.phones.iter_mut().find(|phone| phone.is(who));
        let phone = phone.map(|phone| (phone.is_followed, &mut phone.sightings));
        let person = self.people.iter_mut().find(|one| one.entity_id == who);
        let person = person.map(|one| (one.person.is_followed, &mut one.sightings));
        let (is_followed, sightings) = phone
            .or(person)
            .ok_or_else(|| PresenceError::Unknown(who.to_owned()))?;
        if !is_followed {
            return Err(PresenceError::NotFollowed(who.to_owned()));
        }
        sightings.note(seen, home.clock().running());
        Ok(())
    }

    /// The view of a phone and its id, if the home shows another one. From now
    /// on it is what the home shows.
    fn change_of_phone(&mut self, index: usize, home: &Home) -> Option<(String, View)> {
        let phone = self.phones.get_mut(index)?;
        let (view, _) = view(&phone.sightings, home.clock().running(), &self.zones);
        if !phone.is_followed || view == phone.shown {
            return None;
        }
        phone.shown = view.clone();
        Some((phone.entity_id.clone()?, view))
    }

    /// The same for a person.
    fn change_of_person(&mut self, index: usize, home: &Home) -> Option<(String, View)> {
        let running = home.clock().running();
        let person = self.people.get_mut(index)?;
        let now = if person.person.is_followed {
            let mut words = Words::default();
            let (own, since) = view(&person.sightings, running, &self.zones);
            words.hear(None, &own, since);
            let mut devices = Vec::new();
            for device in &person.person.devices {
                let phone = self.phones.iter().find(|phone| phone.is(device));
                let id = phone.and_then(|phone| phone.entity_id.as_deref());
                let id = id.unwrap_or(device);
                if let Some(phone) = phone {
                    let (_, since) = view(&phone.sightings, running, &self.zones);
                    words.hear(Some(id), &phone.shown, since);
                } else if let Some(state) = home.states().get(id) {
                    let since = self.news.get(id).map_or(Heard::ZERO, |news| news.heard);
                    words.hear_state(state, since);
                }
                devices.push(id.to_owned());
            }
            words.person(&self.zones).with("device_trackers", devices)
        } else {
            View::new(UNKNOWN)
        };
        let id = person.person.id.as_str();
        let now = now.with("id", id).with("editable", false);
        if now == person.shown {
            return None;
        }
        person.shown = now.clone();
        Some((person.entity_id.clone(), now))
    }
}

/// What a device says with this state, without the name that a person has given
/// it. One that is not reached or not known says nothing.
fn said(state: State) -> Option<(String, Attributes)> {
    let mut attributes = state.attributes;
    attributes.remove("friendly_name");
    let is_silent = [UNKNOWN, UNAVAILABLE].contains(&state.state.as_str());
    (!is_silent).then_some((state.state, attributes))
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
