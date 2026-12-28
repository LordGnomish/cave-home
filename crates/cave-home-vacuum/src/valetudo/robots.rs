// SPDX-License-Identifier: Apache-2.0
//! Which robots there are, and what the home has of each.
//!
//! A robot is itself and not its address: whichever way it is heard, it is
//! found by what tells it from all others, and it has one place in the home.

use super::control::{Does, Handle, Reach, Reached};
use super::facts::{Ability, Facts, Ids};
use super::news::{Way, WayId};
use super::view::{DOCK, Thing, is_room, things};
use super::words;
use crate::label::Lang;
use cave_home_hub::{
    Attributes, Control, DeviceEntry, DeviceInfo, Home, NewEntity, OwnEntity, Refused,
};
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

pub const PLATFORM: &str = "valetudo";

/// What the devices are known by that come over the broker, as Valetudo itself
/// says it there (`backend/lib/mqtt/homeassistant/components/HassComponent.js`).
const BROKER: &str = "mqtt";

/// What a robot is known by whose name on the broker was that of another one
/// before: the name, and what the home knows it by. Two devices with the same
/// identifier would be one.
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
    /// Where it has answered last, also when it does not any more.
    place: Option<IpAddr>,
    /// As the home has been told last.
    device: Option<DeviceInfo>,
    /// What there was when somebody looked last for what is to be removed.
    tidied: BTreeSet<Key>,
    shown: BTreeMap<Key, Shown>,
    /// Whether the home has known it already when it was heard first.
    is_from_before: bool,
}

/// What is known of a robot while nobody knows which one it is.
struct Unclear {
    way: Way,
    facts: Facts,
    since: Instant,
    is_said: bool,
}

pub struct Robots {
    home: Home,
    reached: Arc<Reached>,
    lang: Lang,
    /// By what the home knows them by.
    all: BTreeMap<String, Robot>,
    /// What came from a broker and can be about one of several robots.
    unclear: BTreeMap<WayId, Unclear>,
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

/// The ids of this `kind` that `device` has.
fn ids_of(device: &DeviceEntry, kind: &str) -> Vec<String> {
    let known = device.identifiers.iter();
    let known = known.filter(|(of, _)| of == kind);
    known.map(|(_, id)| id.clone()).collect()
}

fn part_of(unique_id: &str) -> &str {
    unique_id.split_once('/').map_or("", |(_, part)| part)
}

impl Way {
    /// Where the robot is in the network. `None` on a broker, and at a host
    /// whose address nobody knows here.
    fn ip(&self) -> Option<IpAddr> {
        match self {
            Self::Address { http, .. } => http.address.ip(),
            Self::Broker { .. } => None,
        }
    }
}

impl Robot {
    /// The way to it that counts now: its address, else its name on the broker.
    /// The broker can have kept that it is there by an old name as well.
    fn way(&self) -> Option<&(Way, Facts)> {
        let by_name = self.ids.topic.clone().map(WayId::Broker);
        let first = self.ways.first_key_value();
        let is_address = first.is_some_and(|(id, _)| matches!(id, WayId::Address(_)));
        let named = by_name.and_then(|name| self.ways.get(&name));
        named
            .filter(|_| !is_address)
            .or_else(|| first.map(|(_, way)| way))
    }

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

    /// The robot `uid` as a device. `is_taken` says whether its name on the
    /// broker is that of another device.
    fn device(&self, uid: &str, name: &str, facts: &Facts, is_taken: bool) -> DeviceInfo {
        let system = self.ids.system.iter();
        let system = system.map(|id| (PLATFORM.to_owned(), id.clone()));
        let topic = self.ids.topic.iter();
        let topic = topic.map(|topic| {
            let name = last_word(topic);
            if is_taken {
                (SHARED.to_owned(), format!("{name} {uid}"))
            } else {
                (BROKER.to_owned(), name.to_owned())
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
            unclear: BTreeMap::new(),
        }
    }

    /// This is known of a robot by the way `id` now, or it cannot be reached
    /// that way any more.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hear(&mut self, id: &WayId, way: Way, facts: Option<Facts>) -> Result<(), Refused> {
        let is_there = facts.is_some();
        self.take_in(id, way, facts)?;
        // Whoever answers at an address says who it is, and that can say who the
        // others are.
        if is_there && matches!(id, WayId::Address(_)) {
            self.bring_home()?;
            for (id, unclear) in std::mem::take(&mut self.unclear) {
                self.take_in(&id, unclear.way, Some(unclear.facts))?;
                if let Some(still) = self.unclear.get_mut(&id) {
                    (still.since, still.is_said) = (unclear.since, unclear.is_said);
                }
            }
        }
        Ok(())
    }

    /// When a person has to hear next that a robot cannot be told from others,
    /// if it stays like that for `patience`.
    pub fn next_word(&self, patience: Duration) -> Option<Instant> {
        let unclear = self.unclear.values().filter(|unclear| !unclear.is_said);
        unclear.map(|unclear| unclear.since + patience).min()
    }

    /// Have the log say which robots cannot be told from others for so long.
    pub fn say(&mut self, patience: Duration) {
        for (id, unclear) in &mut self.unclear {
            if unclear.is_said || unclear.since.elapsed() < patience {
                continue;
            }
            unclear.is_said = true;
            let WayId::Broker(topic) = id else { continue };
            tracing::warn!(
                target: "cave_home_vacuum",
                "a robot vacuum has the name `{}` that several of yours have had, so your home \
                 cannot tell which one it is; write down its address in `configuration.yaml`, \
                 under `robots` in `valetudo`, with `username` and `password` if its page asks \
                 for them",
                last_word(topic)
            );
        }
    }

    /// What came from the broker belongs to whoever is at the address that it
    /// names, also if it was taken for another robot before that one answered.
    fn bring_home(&mut self) -> Result<(), Refused> {
        let mut astray = Vec::new();
        for (uid, robot) in &self.all {
            for (id, (way, facts)) in &robot.ways {
                if self.at(&facts.addresses).is_some_and(|there| there != uid) {
                    astray.push((id.clone(), way.clone(), facts.clone()));
                }
            }
        }
        for (id, way, facts) in astray {
            self.take_in(&id, way, Some(facts))?;
        }
        Ok(())
    }

    /// The robot that is connected at one of `addresses`, as they came from the
    /// broker. `None` if there is none, or more than one.
    fn at(&self, addresses: &[IpAddr]) -> Option<&String> {
        let is_there = |(way, _): &(Way, Facts)| way.ip().is_some_and(|ip| addresses.contains(&ip));
        let robots = self.all.iter();
        let mut there = robots.filter(|(_, robot)| robot.ways.values().any(is_there));
        there
            .next()
            .filter(|_| there.next().is_none())
            .map(|(uid, _)| uid)
    }

    fn take_in(&mut self, id: &WayId, way: Way, facts: Option<Facts>) -> Result<(), Refused> {
        let earlier = self.unclear.remove(id);
        let mut holders = self.all.iter();
        let before = holders.find(|(_, robot)| robot.ways.contains_key(id));
        let before = before.map(|(name, _)| name.clone());
        let now = facts.as_ref().and_then(|facts| self.whose(facts));
        if let Some(before) = before.filter(|before| now.as_ref() != Some(before)) {
            // Another robot is there now, or none.
            if let Some(robot) = self.all.get_mut(&before) {
                robot.ways.remove(id);
            }
            self.show(&before)?;
        }
        let Some(facts) = facts else {
            return Ok(());
        };
        let Some(now) = now else {
            let unclear = Unclear {
                way,
                facts,
                since: earlier.as_ref().map_or_else(Instant::now, |one| one.since),
                is_said: earlier.is_some_and(|one| one.is_said),
            };
            self.unclear.insert(id.clone(), unclear);
            return Ok(());
        };
        if !self.all.contains_key(&now) {
            // One from before is itself, also as long as only the broker knows
            // of it. Another one that has its name now is not taken for it.
            let mut robot = Robot::default();
            robot.ids.system = self.id_from_before(&now);
            robot.is_from_before = !self.devices_of(&now).is_empty();
            self.all.insert(now.clone(), robot);
        }
        let robot = self.all.entry(now.clone()).or_default();
        robot.ids.system = facts.ids.system.clone().or_else(|| robot.ids.system.take());
        robot.ids.topic = facts.ids.topic.clone().or_else(|| robot.ids.topic.take());
        robot.place = way.ip().or(robot.place);
        robot.ways.insert(id.clone(), (way, facts));
        if let (WayId::Address(_), Some(robot)) = (id, self.all.get(&now)) {
            // It says itself by which name it is on the broker. What was heard of
            // it by another one was about another robot, unless that is at the
            // same address: what a page has said about the broker can be old.
            let own = robot.ids.topic.clone().map(WayId::Broker);
            let ways = robot.ways.iter();
            let others = ways.filter(|(id, (_, facts))| {
                matches!(id, WayId::Broker(_))
                    && own.as_ref().is_some_and(|own| own != *id)
                    && self.at(&facts.addresses) != Some(&now)
            });
            let others: Vec<WayId> = others.map(|(id, _)| id.clone()).collect();
            for id in others {
                let robot = self.all.get_mut(&now);
                let Some((way, facts)) = robot.and_then(|robot| robot.ways.remove(&id)) else {
                    continue;
                };
                let unclear = Unclear {
                    way,
                    facts,
                    since: Instant::now(),
                    is_said: false,
                };
                self.unclear.insert(id, unclear);
            }
        }
        self.take_over(&now)?;
        self.show(&now)
    }

    /// Whether the robot with this topic is reached at one of `addresses`, or
    /// at a host whose address nobody knows here. At any other address there is
    /// another robot, which had this topic before.
    pub fn has_address(&self, topic: &str, addresses: &[IpAddr]) -> bool {
        let mut robots = self.all.values();
        robots.any(|robot| {
            let is_near = |way: &Way| {
                matches!(way, Way::Address { .. })
                    && way.ip().is_none_or(|ip| addresses.contains(&ip))
            };
            robot.ids.topic.as_deref() == Some(topic)
                && robot.ways.values().any(|(way, _)| is_near(way))
        })
    }

    /// What the home knows the robot by that these `facts` are about. `None` if it
    /// can be one of several: an order must not go to another robot than the one
    /// it is for.
    fn whose(&self, facts: &Facts) -> Option<String> {
        // Where it is says more than a name that it has now.
        if let Some(there) = self.at(&facts.addresses) {
            return Some(there.clone());
        }
        let ids = &facts.ids;
        let mut robots = self.all.iter();
        // Its own id says more than a topic.
        let by_id = robots
            .clone()
            .find(|(_, robot)| ids.system.is_some() && robot.ids.system == ids.system);
        if let Some((known, _)) = by_id {
            return Some(known.clone());
        }
        // One from before comes before one that has its name since the start: that
        // is the same robot, and was heard on the broker first.
        if let Some(known) = ids.system.as_deref().and_then(|id| self.known_by_id(id)) {
            return Some(known);
        }
        if let Some((known, _)) = robots.find(|(_, robot)| robot.is(ids)) {
            return Some(known.clone());
        }
        let topic = ids.topic.as_deref().map(last_word);
        let mut before = self.known_before(ids);
        let Some(known) = before.pop_first() else {
            return ids.system.clone().or_else(|| Some(self.free_name(topic?)));
        };
        before.is_empty().then_some(known)
    }

    /// What the home can know a robot by that is new and has this `name` on the
    /// broker. Another one can have begun with that name, and is known by it.
    fn free_name(&self, name: &str) -> String {
        let entities = self.home.entities().list();
        let ours = entities.iter().filter(|entity| entity.platform == PLATFORM);
        let taken: BTreeSet<&str> = ours
            .map(|entity| robot_of(&entity.unique_id))
            .chain(self.all.keys().map(String::as_str))
            .collect();
        let mut free = name.to_owned();
        let mut number = 2;
        while taken.contains(free.as_str()) {
            free = format!("{name}-{number}");
            number += 1;
        }
        free
    }

    /// Each robot of the home, also from before this start, with its device.
    fn known(&self) -> BTreeMap<String, DeviceEntry> {
        let entities = self.home.entities().list().into_iter();
        let ours = entities.filter(|entity| entity.platform == PLATFORM);
        ours.filter_map(|entity| {
            let device = self.home.devices().get(entity.device_id.as_deref()?)?;
            Some((robot_of(&entity.unique_id).to_owned(), device))
        })
        .collect()
    }

    /// What the home knows the robot with the id `system` by from before.
    fn known_by_id(&self, system: &str) -> Option<String> {
        let robots = self.known();
        // Its own name comes first: in a home from before, its device can be that
        // of another robot as well.
        if robots.contains_key(system) {
            return Some(system.to_owned());
        }
        // It was on the broker first, and has a name from there.
        let mut robots = robots.into_iter();
        let known = robots.find(|(robot, device)| {
            let systems = ids_of(device, PLATFORM);
            systems.iter().any(|id| id == system) && !systems.contains(robot)
        });
        known.map(|(robot, _)| robot)
    }

    /// What the home knows it by from before this start, by its name on the
    /// broker: one, or several if more than one robot had that.
    fn known_before(&self, ids: &Ids) -> BTreeSet<String> {
        let Some(topic) = ids.topic.as_deref().map(last_word) else {
            return BTreeSet::new();
        };
        let had_it = |device: &DeviceEntry| {
            let shared = ids_of(device, SHARED);
            let mut shared = shared.iter().filter_map(|known| known.split_once(' '));
            let is_it = |known: &String| known == topic;
            ids_of(device, BROKER).iter().any(is_it)
                || ids_of(device, PLATFORM).iter().any(is_it)
                || shared.any(|(name, _)| name == topic)
        };
        // One with another id is another one.
        let can_be =
            |device: &DeviceEntry| ids.system.is_none() || ids_of(device, PLATFORM).is_empty();
        let known = self.known().into_iter();
        let known = known.filter(|(_, device)| had_it(device) && can_be(device));
        // One that is there and has another name now is not it.
        let is_elsewhere = |robot: &str| {
            self.all.get(robot).is_some_and(|robot| {
                let now = robot.ids.topic.as_deref().map(last_word);
                !robot.ways.is_empty() && now.is_some_and(|now| now != topic)
            })
        };
        let known = known.filter(|(robot, _)| !is_elsewhere(robot));
        known.map(|(robot, _)| robot).collect()
    }

    /// The devices in the home that things of the robot `uid` belong to.
    fn devices_of(&self, uid: &str) -> Vec<DeviceEntry> {
        let entities = self.home.entities().list().into_iter();
        let own = entities
            .filter(|entity| entity.platform == PLATFORM && robot_of(&entity.unique_id) == uid);
        let ids: BTreeSet<String> = own.filter_map(|entity| entity.device_id).collect();
        let devices = ids.iter().filter_map(|id| self.home.devices().get(id));
        devices.collect()
    }

    /// Whether a person has named the robot `uid` or one of its things, or has put
    /// it into a room.
    fn is_seen_to(&self, uid: &str) -> bool {
        let entities = self.home.entities().list();
        let mut own = entities
            .iter()
            .filter(|entity| entity.platform == PLATFORM && robot_of(&entity.unique_id) == uid);
        let mut devices = self.devices_of(uid).into_iter();
        own.any(|entity| entity.name.is_some() || entity.area_id.is_some())
            || devices.any(|device| device.name_by_user.is_some() || device.area_id.is_some())
    }

    /// The id that the hardware of the robot `uid` had before this start. `None`
    /// if nobody knows it, or its device is that of several robots.
    fn id_from_before(&self, uid: &str) -> Option<String> {
        let devices = self.devices_of(uid);
        let mut ids = devices.iter().flat_map(|device| {
            let known = device.identifiers.iter();
            known.filter(|(kind, _)| kind == PLATFORM)
        });
        match (ids.next(), ids.next()) {
            (Some((_, id)), None) => Some(id.clone()),
            _ => None,
        }
    }

    /// Whether the name on the broker of the robot `uid` is that of the device of
    /// another robot.
    fn is_taken(&self, uid: &str) -> bool {
        let Some(ids) = self.all.get(uid).map(|robot| &robot.ids) else {
            return false;
        };
        let Some(topic) = &ids.topic else {
            return false;
        };
        let name = (BROKER.to_owned(), last_word(topic).to_owned());
        let own_id = ids.system.clone().map(|id| (PLATFORM.to_owned(), id));
        let own: Vec<String> = self.devices_of(uid).into_iter().map(|own| own.id).collect();
        let mut devices = self.known().into_values();
        devices.any(|device| {
            let known = &device.identifiers;
            let is_own =
                own.contains(&device.id) || own_id.as_ref().is_some_and(|id| known.contains(id));
            known.contains(&name) && !is_own
        })
    }

    /// Whether what the broker says at `id` is about another robot than `uid`,
    /// because it names the address where that one is, or was last.
    fn is_of_another(&self, uid: &str, id: &WayId) -> bool {
        let mut others = self.all.iter().filter(|(other, _)| *other != uid);
        others.any(|(other, robot)| {
            robot.ways.get(id).is_some_and(|(_, facts)| {
                let addresses = &facts.addresses;
                self.at(addresses).map_or_else(
                    || robot.place.is_some_and(|place| addresses.contains(&place)),
                    |there| there == other,
                )
            })
        })
    }

    /// The robot `now` has turned out to be the one on its topic. Whatever was
    /// taken for another robot because of that is this one.
    fn take_over(&mut self, now: &str) -> Result<(), Refused> {
        let ids = self.all.get(now).map(|robot| robot.ids.clone());
        let Some(topic) = ids.and_then(|ids| ids.topic) else {
            return Ok(());
        };
        if self.is_of_another(now, &WayId::Broker(topic.clone())) {
            // That was its name once. It has the one that it is heard by, if any.
            if let Some(robot) = self.all.get_mut(now) {
                robot.ids.topic = robot.ways.keys().find_map(|id| match id {
                    WayId::Broker(topic) => Some(topic.clone()),
                    WayId::Address(_) => None,
                });
            }
            return Ok(());
        }
        let others: Vec<String> = self
            .all
            .iter()
            .filter(|(name, robot)| *name != now && robot.ids.topic.as_ref() == Some(&topic))
            .map(|(name, _)| name.clone())
            .collect();
        for other in others {
            let is_seen_to = self.is_seen_to(&other);
            let Some(robot) = self.all.get_mut(&other) else {
                continue;
            };
            robot.ids.topic = None;
            let way = robot.ways.remove_entry(&WayId::Broker(topic.clone()));
            if robot.ids.system.is_none() && !robot.is_from_before && !is_seen_to {
                // It never was a robot of its own, and the next one with that name
                // is another one. One from before stays, and so does one that a
                // person has seen to: only a person knows whether it is gone.
                let things = self.home.own_entities(PLATFORM).into_iter();
                for thing in things.filter(|thing| robot_of(thing.unique_id()) == other) {
                    unless_stopped(thing.forget())?;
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
        let is_taken = self.is_taken(uid);
        let Some(robot) = self.all.get_mut(uid) else {
            return Ok(());
        };
        let Some((way, facts)) = robot.way().cloned() else {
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
        let device = robot.device(uid, &name, &facts, is_taken);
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
            // Without a map it knows no room, and has them again with the next one.
            let has_lost_its_map = facts.can.has(Ability::Rooms) && facts.rooms.is_empty();
            self.tidy(uid, &things, has_lost_its_map)?;
        }
        Ok(())
    }

    /// Remove from the home what the robot cannot do any more, also what the
    /// home knows from before this start. Rooms stay if it `has_lost_its_map`.
    fn tidy(&mut self, uid: &str, there: &[Thing], has_lost_its_map: bool) -> Result<(), Refused> {
        for entity in self.home.own_entities(PLATFORM) {
            let (domain, id) = (entity.domain(), entity.unique_id());
            let part = part_of(id);
            let is_there = |thing: &Thing| thing.domain == domain && thing.part == part;
            let can_come_back = part == DOCK || has_lost_its_map && is_room(part);
            if robot_of(id) != uid || can_come_back || there.iter().any(is_there) {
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

#[cfg(test)]
mod tests {
    use super::super::tests::support::{House, Log, TestResult};
    use super::*;
    use cave_home_mqtt::broker::auth::Authenticator;
    use cave_home_mqtt::broker::{Broker, BrokerConfig};
    use cave_home_mqtt::runtime::Server;

    /// One that somebody has read about is not told again because of the next.
    #[tokio::test]
    async fn each_robot_that_cannot_be_told_is_told_once() -> TestResult {
        let house = House::empty()?;
        let broker = Broker::new(BrokerConfig::default(), Authenticator::default());
        let server = Server::new(broker);
        let publisher = server.local_client("valetudo").await?.publisher();
        let mut robots = Robots::new(house.home.clone(), Arc::default(), Lang::En);
        for (topic, is_said) in [("valetudo/one", true), ("valetudo/two", false)] {
            let way = Way::Broker {
                publisher: publisher.clone(),
                topic: topic.to_owned(),
            };
            let unclear = Unclear {
                way,
                facts: Facts::default(),
                since: Instant::now(),
                is_said,
            };
            let id = WayId::Broker(topic.to_owned());
            robots.unclear.insert(id, unclear);
        }
        let (log, _listening) = Log::listen();
        let hour = Duration::from_secs(3600);
        assert!(robots.next_word(hour) > Some(Instant::now()));
        robots.say(hour);
        assert_eq!(log.lines().len(), 0);
        robots.say(Duration::ZERO);
        robots.say(Duration::ZERO);
        let lines = log.lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("`two`"), "{lines:?}");
        assert_eq!(robots.next_word(hour), None);
        house.stop().await
    }

    /// Neither the name of one that the home knows, nor that of one that was
    /// heard since the start, whose things a person has removed.
    #[tokio::test]
    async fn a_new_robot_has_a_name_that_nobody_has() -> TestResult {
        let house = House::empty()?;
        let known = NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: "up/battery".to_owned(),
            domain: "sensor".to_owned(),
            name: "Battery".to_owned(),
            device: None,
        };
        house.home.add(known, None)?;
        let mut robots = Robots::new(house.home.clone(), Arc::default(), Lang::En);
        robots.all.insert("up-2".to_owned(), Robot::default());
        assert_eq!(robots.free_name("up"), "up-3");
        assert_eq!(robots.free_name("up-2"), "up-2-2");
        assert_eq!(robots.free_name("down"), "down");
        house.stop().await
    }
}
