// SPDX-License-Identifier: Apache-2.0
//! Which robots there are, and what the home has of each.
//!
//! A robot is itself and not its address: whichever way it is heard, it is
//! found by what tells it from all others, and it has one place in the home.

use super::control::{Does, Handle, Reach, Reached};
use super::facts::{Facts, Ids};
use super::news::{Way, WayId};
use super::view::{DOCK, Thing, things};
use super::words;
use crate::label::Lang;
use cave_home_hub::{
    Attributes, Control, DeviceEntry, DeviceInfo, Home, NewEntity, OwnEntity, Refused,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const PLATFORM: &str = "valetudo";

/// What the devices are known by that come over the broker, as Valetudo itself
/// says it there (`backend/lib/mqtt/homeassistant/components/HassComponent.js`).
const BROKER: &str = "mqtt";

/// What a robot is known by whose name on the broker was that of another one
/// before: the name and its own id. Two devices with the same identifier would
/// be one.
const SHARED: &str = "valetudo_name";

/// What tells one thing of a robot from the others: its domain and its part.
type Key = (String, String);

/// A thing in the home.
struct Shown {
    entity: OwnEntity,
    name: String,
    does: Option<Does>,
    /// What was reported last, `None` while it is not available.
    reported: Option<(Option<String>, Attributes)>,
}

#[derive(Default)]
struct Robot {
    ids: Ids,
    /// Everything that is known, by the way it came. The first one counts.
    ways: BTreeMap<WayId, (Way, Facts)>,
    /// As the home has been told last.
    device: Option<DeviceInfo>,
    /// What there was when somebody looked last for what is to be removed.
    tidied: BTreeSet<Key>,
    shown: BTreeMap<Key, Shown>,
}

pub struct Robots {
    home: Home,
    reached: Arc<Reached>,
    lang: Lang,
    /// By what the home knows them by.
    all: BTreeMap<String, Robot>,
}

/// An error only if the home has stopped. Anything else is about one thing,
/// which somebody has removed: it stays away, and the others stay as they are.
fn unless_stopped<T>(told: Result<T, Refused>) -> Result<Option<T>, Refused> {
    match told {
        Ok(done) => Ok(Some(done)),
        Err(Refused::Stopped) => Err(Refused::Stopped),
        Err(refused) => {
            tracing::debug!(target: "cave_home_vacuum", "{refused}");
            Ok(None)
        }
    }
}

/// The last word of a topic: what the robot is called on its broker.
fn last_word(topic: &str) -> &str {
    topic.rsplit('/').next().unwrap_or(topic)
}

/// What the home knows a robot by, from the id of one of its things.
fn robot_of(unique_id: &str) -> &str {
    unique_id
        .split_once('/')
        .map_or(unique_id, |(robot, _)| robot)
}

fn part_of(unique_id: &str) -> &str {
    unique_id.split_once('/').map_or("", |(_, part)| part)
}

impl Robot {
    /// Whether what has these `ids` is this robot.
    fn is(&self, ids: &Ids) -> bool {
        if let (Some(one), Some(other)) = (&self.ids.system, &ids.system) {
            return one == other;
        }
        if self.ids.topic.is_some() && self.ids.topic == ids.topic {
            return true;
        }
        // Without a setting its name on the broker is its id.
        let is_named = |system: &Option<String>, topic: &Option<String>| {
            let name = topic.as_deref().map(last_word);
            system.is_some() && system.as_deref() == name
        };
        is_named(&self.ids.system, &ids.topic) || is_named(&ids.system, &self.ids.topic)
    }

    /// The robot as a device. `is_taken` says whether its name on the broker is
    /// that of another device.
    fn device(&self, name: &str, facts: &Facts, is_taken: bool) -> DeviceInfo {
        let system = self.ids.system.iter();
        let system = system.map(|id| (PLATFORM.to_owned(), id.clone()));
        let topic = self.ids.topic.iter();
        let topic = topic.map(|topic| {
            let name = last_word(topic);
            match &self.ids.system {
                Some(system) if is_taken => (SHARED.to_owned(), format!("{name} {system}")),
                _ => (BROKER.to_owned(), name.to_owned()),
            }
        });
        let about = &facts.about;
        DeviceInfo {
            identifiers: system.chain(topic).collect(),
            manufacturer: about.manufacturer.clone(),
            model: about.model.clone(),
            name: Some(name.to_owned()),
            sw_version: about.version.clone(),
            ..DeviceInfo::default()
        }
    }

    /// None of its things is available, apart from those in `there`.
    fn hide(&mut self, there: &[Thing]) -> Result<(), Refused> {
        for ((domain, part), shown) in &mut self.shown {
            let is_there = |thing: &Thing| thing.domain == domain && thing.part == *part;
            if shown.reported.is_some() && !there.iter().any(is_there) {
                unless_stopped(shown.entity.set_available(false))?;
                shown.reported = None;
            }
        }
        Ok(())
    }
}

/// What a robot is called: by the household, else by its maker, else what it is.
fn name(facts: &Facts, lang: Lang) -> String {
    let about = &facts.about;
    let model = about.model.clone().map(|model| {
        let maker = about.manufacturer.as_deref().unwrap_or_default();
        if model.starts_with(maker) {
            model
        } else {
            format!("{maker} {model}")
        }
    });
    let name = about.name.clone().or(model);
    name.unwrap_or_else(|| words::robot(lang).to_owned())
}

impl Robots {
    pub const fn new(home: Home, reached: Arc<Reached>, lang: Lang) -> Self {
        Self {
            home,
            reached,
            lang,
            all: BTreeMap::new(),
        }
    }

    /// This is known of a robot by the way `id` now, or it cannot be reached
    /// that way any more.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hear(&mut self, id: &WayId, way: Way, facts: Option<Facts>) -> Result<(), Refused> {
        let mut holders = self.all.iter();
        let before = holders.find(|(_, robot)| robot.ways.contains_key(id));
        let before = before.map(|(name, _)| name.clone());
        let now = facts.as_ref().and_then(|facts| self.whose(&facts.ids));
        if let Some(before) = before.filter(|before| now.as_ref() != Some(before)) {
            // Another robot is there now, or none.
            if let Some(robot) = self.all.get_mut(&before) {
                robot.ways.remove(id);
            }
            self.show(&before)?;
        }
        let (Some(now), Some(facts)) = (now, facts) else {
            return Ok(());
        };
        let robot = self.all.entry(now.clone()).or_default();
        robot.ids.system = facts.ids.system.clone().or_else(|| robot.ids.system.take());
        robot.ids.topic = facts.ids.topic.clone().or_else(|| robot.ids.topic.take());
        robot.ways.insert(id.clone(), (way, facts));
        self.take_over(&now)?;
        self.show(&now)
    }

    /// Whether the robot with this topic can be reached at an address.
    pub fn has_address(&self, topic: &str) -> bool {
        let mut robots = self.all.values();
        robots.any(|robot| {
            robot.ids.topic.as_deref() == Some(topic)
                && robot
                    .ways
                    .keys()
                    .any(|way| matches!(way, WayId::Address(_)))
        })
    }

    /// What the home knows the robot with these `ids` by. `None` if it can be one
    /// of several: an order must not go to another robot than the one it is for.
    fn whose(&self, ids: &Ids) -> Option<String> {
        let mut robots = self.all.iter();
        // Its own id says more than a topic.
        let by_id = robots
            .clone()
            .find(|(_, robot)| ids.system.is_some() && robot.ids.system == ids.system);
        let known = by_id.or_else(|| robots.find(|(_, robot)| robot.is(ids)));
        if let Some((known, _)) = known {
            return Some(known.clone());
        }
        let topic = ids.topic.as_deref().map(last_word);
        let mut before = self.known_before(ids);
        let Some(known) = before.pop_first() else {
            return ids.system.clone().or_else(|| topic.map(str::to_owned));
        };
        if before.is_empty() {
            return Some(known);
        }
        tracing::debug!(
            target: "cave_home_vacuum",
            "several robots had the name {topic:?} on the broker"
        );
        None
    }

    /// What the home knows it by from before this start: one, or several if more
    /// than one robot had its name on the broker.
    fn known_before(&self, ids: &Ids) -> BTreeSet<String> {
        let entities = self.home.entities().list();
        let ours = entities.iter().filter(|entity| entity.platform == PLATFORM);
        // Each robot with its device.
        let robots: BTreeMap<&str, _> = ours
            .filter_map(|entity| {
                let device = self.home.devices().get(entity.device_id.as_deref()?)?;
                Some((robot_of(&entity.unique_id), device))
            })
            .collect();
        let of = |device: &DeviceEntry, kind: &str| -> Vec<String> {
            let known = device.identifiers.iter();
            let known = known.filter(|(of, _)| of == kind);
            known.map(|(_, id)| id.clone()).collect()
        };
        if let Some(system) = &ids.system {
            // Its own name comes first: in a home from before, its device can be
            // that of another robot as well.
            if robots.contains_key(system.as_str()) {
                return BTreeSet::from([system.clone()]);
            }
            // It was on the broker first, and has a name from there.
            let known = robots.iter().find(|(robot, device)| {
                let systems = of(device, PLATFORM);
                systems.contains(system) && !systems.iter().any(|other| other == *robot)
            });
            if let Some((known, _)) = known {
                return BTreeSet::from([(*known).to_owned()]);
            }
        }
        let Some(topic) = ids.topic.as_deref().map(last_word) else {
            return BTreeSet::new();
        };
        let had_it = |device: &DeviceEntry| {
            let shared = of(device, SHARED);
            let mut shared = shared.iter().filter_map(|known| known.split_once(' '));
            let is_it = |known: &String| known == topic;
            of(device, BROKER).iter().any(is_it)
                || of(device, PLATFORM).iter().any(is_it)
                || shared.any(|(name, _)| name == topic)
        };
        // One with another id is another one.
        let can_be = |device: &DeviceEntry| ids.system.is_none() || of(device, PLATFORM).is_empty();
        let known = robots.into_iter();
        let known = known.filter(|(_, device)| had_it(device) && can_be(device));
        known.map(|(robot, _)| robot.to_owned()).collect()
    }

    /// Whether the name on the broker in `ids` is that of a device with another
    /// id.
    fn is_taken(&self, ids: &Ids) -> bool {
        let (Some(system), Some(topic)) = (&ids.system, &ids.topic) else {
            return false;
        };
        let name = (BROKER.to_owned(), last_word(topic).to_owned());
        let own = (PLATFORM.to_owned(), system.clone());
        let mut devices = self.home.devices().list().into_iter();
        devices.any(|device| {
            let has_an_id = device.identifiers.iter().any(|(kind, _)| kind == PLATFORM);
            let known = &device.identifiers;
            has_an_id && known.contains(&name) && !known.contains(&own)
        })
    }

    /// The robot `now` has turned out to be the one on its topic. Whatever was
    /// taken for another robot because of that is this one.
    fn take_over(&mut self, now: &str) -> Result<(), Refused> {
        let ids = self.all.get(now).map(|robot| robot.ids.clone());
        let Some(topic) = ids.and_then(|ids| ids.topic) else {
            return Ok(());
        };
        let others: Vec<String> = self
            .all
            .iter()
            .filter(|(name, robot)| *name != now && robot.ids.topic.as_ref() == Some(&topic))
            .map(|(name, _)| name.clone())
            .collect();
        for other in others {
            let Some(robot) = self.all.get_mut(&other) else {
                continue;
            };
            robot.ids.topic = None;
            let way = robot.ways.remove_entry(&WayId::Broker(topic.clone()));
            if robot.ids.system.is_none() {
                // It never was a robot of its own.
                for shown in robot.shown.values() {
                    unless_stopped(shown.entity.remove())?;
                }
                self.all.remove(&other);
                self.reached.set(&other, None);
            } else {
                self.show(&other)?;
            }
            if let (Some((id, way)), Some(robot)) = (way, self.all.get_mut(now)) {
                robot.ways.entry(id).or_insert(way);
            }
        }
        Ok(())
    }

    /// Have the home show `name` as it is.
    fn show(&mut self, uid: &str) -> Result<(), Refused> {
        let ids = self.all.get(uid).map(|robot| &robot.ids);
        let is_taken = ids.is_some_and(|ids| self.is_taken(ids));
        let Some(robot) = self.all.get_mut(uid) else {
            return Ok(());
        };
        let Some((way, facts)) = robot.ways.values().next().cloned() else {
            self.reached.set(uid, None);
            return robot.hide(&[]);
        };
        let reach = Reach {
            way,
            can: Arc::new(facts.can.clone()),
            rooms: Arc::new(facts.rooms.clone()),
            map: facts.map.clone(),
        };
        self.reached.set(uid, Some(reach));

        let name = name(&facts, self.lang);
        let device = robot.device(&name, &facts, is_taken);
        let is_as_before = robot.device.as_ref() == Some(&device);
        let offset = self.home.clock().now().offset().whole_minutes();
        let things = things(&facts, self.lang, i32::from(offset));
        for thing in &things {
            let key = (thing.domain.to_owned(), thing.part.clone());
            let called = thing.label.as_ref().map_or_else(
                || name.clone(),
                |label| format!("{name} {}", label.text(self.lang)),
            );
            let is_new = robot.shown.get(&key).is_none_or(|shown| {
                !is_as_before || shown.name != called || shown.does != thing.does
            });
            if is_new {
                let new = NewEntity {
                    platform: PLATFORM.to_owned(),
                    unique_id: if thing.part.is_empty() {
                        uid.to_owned()
                    } else {
                        format!("{uid}/{}", thing.part)
                    },
                    domain: thing.domain.to_owned(),
                    name: called.clone(),
                    device: Some(device.clone()),
                };
                let control = thing.does.clone().map(|does| {
                    Arc::new(Handle {
                        reached: self.reached.clone(),
                        robot: uid.to_owned(),
                        does,
                        clock: self.home.clock().clone(),
                    }) as Arc<dyn Control>
                });
                let Some(entity) = unless_stopped(self.home.add(new, control))? else {
                    continue;
                };
                let before = robot.shown.remove(&key);
                let shown = Shown {
                    entity,
                    name: called,
                    does: thing.does.clone(),
                    reported: before.and_then(|before| before.reported),
                };
                robot.shown.insert(key.clone(), shown);
            }
            if let Some(shown) = robot.shown.get_mut(&key) {
                let now = (thing.state.clone(), thing.attributes.clone());
                if shown.reported.as_ref() != Some(&now) {
                    let state = thing.state.as_deref().unwrap_or("unknown");
                    unless_stopped(shown.entity.report(state, thing.attributes.clone()))?;
                    shown.reported = Some(now);
                }
            }
        }
        robot.device = Some(device);
        robot.hide(&things)?;
        let keys = things.iter();
        let keys = keys.map(|thing| (thing.domain.to_owned(), thing.part.clone()));
        let keys: BTreeSet<Key> = keys.collect();
        if facts.is_complete && robot.tidied != keys {
            robot.tidied = keys;
            self.tidy(uid, &things)?;
        }
        Ok(())
    }

    /// Remove from the home what the robot cannot do any more, also what the
    /// home knows from before this start.
    fn tidy(&mut self, uid: &str, there: &[Thing]) -> Result<(), Refused> {
        for entity in self.home.own_entities(PLATFORM) {
            let (domain, id) = (entity.domain(), entity.unique_id());
            let part = part_of(id);
            let is_there = |thing: &Thing| thing.domain == domain && thing.part == part;
            if robot_of(id) != uid || part == DOCK || there.iter().any(is_there) {
                continue;
            }
            unless_stopped(entity.remove())?;
            if let Some(robot) = self.all.get_mut(uid) {
                robot.shown.remove(&(domain.to_owned(), part.to_owned()));
            }
        }
        Ok(())
    }

    /// Nobody speaks for the robots any more.
    pub fn leave(&mut self) {
        for (uid, robot) in &mut self.all {
            self.reached.set(uid, None);
            if robot.hide(&[]).is_err() {
                // The home has stopped before.
                return;
            }
        }
    }
}
