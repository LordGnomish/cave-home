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
use cave_home_hub::{Attributes, Control, DeviceInfo, Home, NewEntity, OwnEntity, Refused};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const PLATFORM: &str = "valetudo";

/// What the devices are known by that come over the broker, as Valetudo itself
/// says it there (`backend/lib/mqtt/homeassistant/components/HassComponent.js`).
const BROKER: &str = "mqtt";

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

    /// The robot as a device.
    fn device(&self, name: &str, facts: &Facts) -> DeviceInfo {
        let system = self.ids.system.iter();
        let system = system.map(|id| (PLATFORM.to_owned(), id.clone()));
        let topic = self.ids.topic.iter();
        let topic = topic.map(|topic| (BROKER.to_owned(), last_word(topic).to_owned()));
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
        let now = facts.as_ref().map(|facts| self.whose(&facts.ids));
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

    /// What the home knows the robot with these `ids` by.
    fn whose(&self, ids: &Ids) -> String {
        let mut robots = self.all.iter();
        // Its own id says more than a topic.
        let by_id = robots
            .clone()
            .find(|(_, robot)| ids.system.is_some() && robot.ids.system == ids.system);
        let known = by_id.or_else(|| robots.find(|(_, robot)| robot.is(ids)));
        if let Some((known, _)) = known {
            return known.clone();
        }
        let topic = ids.topic.as_deref().map(last_word);
        self.known_before(ids)
            .or_else(|| ids.system.clone())
            .or_else(|| topic.map(str::to_owned))
            .unwrap_or_default()
    }

    /// What the home knows it by from before this start.
    fn known_before(&self, ids: &Ids) -> Option<String> {
        let topic = ids.topic.as_deref().map(last_word);
        let entities = self.home.entities().list();
        let ours = entities.iter().filter(|entity| entity.platform == PLATFORM);
        let mut by_topic = None;
        for entity in ours {
            let device = entity.device_id.as_deref();
            let Some(device) = device.and_then(|id| self.home.devices().get(id)) else {
                continue;
            };
            let known = |kind: &str| {
                let mut known = device.identifiers.iter();
                known.find(|(of, _)| of == kind).map(|(_, id)| &**id)
            };
            let robot = robot_of(&entity.unique_id);
            if ids.system.is_some() && known(PLATFORM) == ids.system.as_deref() {
                return Some(robot.to_owned());
            }
            let is_other = known(PLATFORM).is_some() && ids.system.is_some();
            let has_name = known(BROKER).or_else(|| known(PLATFORM)) == topic;
            if topic.is_some() && has_name && !is_other {
                by_topic = Some(robot.to_owned());
            }
        }
        by_topic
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
        let device = robot.device(&name, &facts);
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
