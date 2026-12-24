// SPDX-License-Identifier: Apache-2.0
//! The robots that talk to the household's broker.
//!
//! Valetudo describes itself there as Homie devices do
//! (<https://homieiot.github.io/specification/spec-core-v4_0_0/>): below
//! `valetudo/` and the name of the robot is a node for everything it says and
//! for everything it can do (`backend/lib/mqtt`). All of it is retained, so it
//! does not matter who was there first. What the home wants to hear it asks for
//! node by node: the map is there twice, and one of them is enough.

use super::facts::{
    Ability, About, Can, Error, Facts, Ids, MOST, Part, Says, Told, Unit, is_id, one_line, percent,
};
use super::link::Pace;
use super::map::{LONGEST_MAP, Map};
use super::news::{News, Way, WayId};
use super::wire::{is_bin_full, whole, words};
use super::{MOST_ROBOTS, facts::Room, until};
use cave_home_mqtt::runtime::{LocalClient, Message, Publisher};
use flate2::read::ZlibDecoder;
use serde_json::{Map as Fields, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// The longest message that is read, unless it is a map.
const LONGEST: usize = 64 * 1024;

/// How much room there is for everything that one robot says, with the topics.
/// Robots need a small part of it.
const ROOM: usize = 256 * 1024;

const MAP: &str = "MapData/map-data";

/// Where a robot says at which addresses it is.
const IPS: &str = "WifiConfigurationCapability/ips";

/// What is listened to of every name, to find out that it is a robot. What says
/// nothing there takes no place of one.
const KIND: &str = "$implementation";

/// What is listened to of every robot, to find out what it has.
const FIRST: [&str; 3] = ["$state", "$name", "$nodes"];

/// What a robot says at [`KIND`].
const OURS: &str = "Valetudo";

/// What to listen to of a node with this name, below it.
fn below(node: &str) -> &'static [&'static str] {
    match node {
        "StatusStateAttribute"
        | "BatteryStateAttribute"
        | "AttachmentStateAttribute"
        | "DockStatusStateAttribute"
        | "DockComponentStateAttribute"
        | "CurrentStatisticsCapability" => &["+"],
        "FanSpeedControlCapability"
        | "WaterUsageControlCapability"
        | "OperationModeControlCapability" => &["preset", "preset/$format"],
        "ConsumableMonitoringCapability" => &["+", "+/$unit"],
        "CarpetModeControlCapability" => &["enabled"],
        "WifiConfigurationCapability" => &["ips"],
        "ValetudoEvents" => &["valetudo_events"],
        "MapData" => &["segments", "map-data"],
        _ => &[],
    }
}

/// One robot, as far as it has been heard.
#[derive(Default)]
struct Heard {
    /// Everything it has said last, by the topic below its own.
    values: BTreeMap<String, String>,
    map: Option<Arc<Map>>,
    is_there: bool,
}

impl Heard {
    fn value(&self, topic: &str) -> Option<&str> {
        self.values.get(topic).map(String::as_str)
    }

    /// Whether there is room for `value` in the place of what was said last at
    /// `topic`.
    fn has_room(&self, topic: &str, value: &str) -> bool {
        let others = self.values.iter().filter(|(known, _)| *known != topic);
        let taken: usize = others.map(|(topic, value)| topic.len() + value.len()).sum();
        taken + topic.len() + value.len() <= ROOM
    }

    fn word(&self, topic: &str) -> Option<String> {
        let word = self.value(topic).filter(|word| is_id(word));
        word.map(str::to_owned)
    }

    fn number(&self, topic: &str) -> Option<u64> {
        whole(self.value(topic)?.parse().ok()?)
    }

    /// The words of a list, separated by commas.
    fn list(&self, topic: &str) -> impl Iterator<Item = String> {
        let list = self.value(topic).unwrap_or_default().split(',');
        words(list.map(|word| word.trim().to_owned()).collect())
    }

    fn nodes(&self) -> BTreeSet<String> {
        self.list("$nodes").collect()
    }

    /// Note whether it is there.
    fn look(&mut self) {
        let is_ours = self.value(KIND) == Some(OURS);
        self.is_there = is_ours
            && match self.value("$state") {
                Some("ready") => true,
                // It describes itself anew, or has had trouble with the broker.
                Some("init" | "alert") => self.is_there,
                _ => false,
            };
    }

    /// Everything about it that the home wants to know.
    fn facts(&self, prefix: &str, name: &str) -> Facts {
        let nodes = self.nodes();
        let can = self.can(&nodes);
        let segments: Option<Fields<String, Value>> = self.json("MapData/segments");
        let rooms = segments.unwrap_or_default();
        let rooms = rooms.iter().take(MOST);
        let addresses = self.value(IPS);
        let addresses = addresses.unwrap_or_default().split(',');
        Facts {
            ids: Ids {
                system: None,
                topic: Some(format!("{prefix}/{name}")),
            },
            about: self.about(name),
            told: self.told(&can),
            can,
            says: self.says(),
            rooms: rooms
                .filter_map(|(id, name)| Room::new(id, name.as_str()))
                .collect(),
            map: self.map.clone(),
            addresses: addresses
                .filter_map(|address| address.trim().parse().ok())
                .take(4)
                .collect(),
            // There is more to be had at its address.
            is_complete: false,
        }
    }

    fn json<T: serde::de::DeserializeOwned>(&self, topic: &str) -> Option<T> {
        serde_json::from_str(self.value(topic)?).ok()
    }

    /// Its name. Without a setting it is made of the model and an id, with
    /// words around them that nobody at home has chosen
    /// (`backend/lib/utils/ValetudoHelper.js`).
    fn about(&self, name: &str) -> About {
        let shown = self.value("$name").and_then(one_line);
        let model = shown.as_deref().and_then(|shown| {
            let model = shown.strip_prefix("Valetudo ")?;
            let (model, last) = model.rsplit_once(' ')?;
            (last == name || is_made_up(last))
                .then(|| one_line(model))
                .flatten()
        });
        About {
            name: shown.filter(|_| model.is_none()),
            model,
            ..About::default()
        }
    }

    fn can(&self, nodes: &BTreeSet<String>) -> Can {
        let mut can = Can {
            attachments: self.list("AttachmentStateAttribute/$properties").collect(),
            dock_parts: self
                .list("DockComponentStateAttribute/$properties")
                .collect(),
            ..Can::default()
        };
        for node in nodes {
            let presets = || self.list(&format!("{node}/preset/$format")).collect();
            let ability = match node.as_str() {
                "BasicControlCapability" => Ability::Control,
                "LocateCapability" => Ability::Locate,
                "MapSegmentationCapability" => Ability::Rooms,
                "ZoneCleaningCapability" => Ability::Zones,
                "GoToLocationCapability" => Ability::GoTo,
                "CarpetModeControlCapability" => Ability::Carpet,
                "AutoEmptyDockManualTriggerCapability" => Ability::EmptyDock,
                "FanSpeedControlCapability" => {
                    can.fan = presets();
                    continue;
                }
                "WaterUsageControlCapability" => {
                    can.water = presets();
                    continue;
                }
                "OperationModeControlCapability" => {
                    can.mode = presets();
                    continue;
                }
                "CurrentStatisticsCapability" => {
                    let kinds: Vec<_> = self.list(&format!("{node}/$properties")).collect();
                    for (kind, ability) in [("area", Ability::Area), ("time", Ability::Time)] {
                        if kinds.iter().any(|known| known == kind) {
                            can.abilities.insert(ability);
                        }
                    }
                    continue;
                }
                "ConsumableMonitoringCapability" => {
                    can.parts = self.parts(node);
                    continue;
                }
                _ => continue,
            };
            can.abilities.insert(ability);
        }
        can
    }

    fn parts(&self, node: &str) -> BTreeMap<Part, Unit> {
        // `brush-main/reset` is there as well, and is no word.
        self.list(&format!("{node}/$properties"))
            .filter_map(|word| {
                let unit = match self.value(&format!("{node}/{word}/$unit")) {
                    Some("%") => Unit::Percent,
                    _ => Unit::Minutes,
                };
                Some((Part::from_word(&word)?, unit))
            })
            .collect()
    }

    fn says(&self) -> Says {
        let status = self.word("StatusStateAttribute/status");
        let trouble: Option<Error> = self.json("StatusStateAttribute/error");
        let trouble = trouble.map(Error::into_trouble).unwrap_or_default();
        let of = |node: &str| {
            let prefix = format!("{node}/");
            let values = self.values.iter();
            values.filter_map(move |(topic, value)| {
                let kind = topic.strip_prefix(&prefix)?;
                (is_id(kind) && is_id(value)).then(|| (kind.to_owned(), value.clone()))
            })
        };
        let battery = self.value("BatteryStateAttribute/level");
        Says {
            trouble: (status.as_deref() == Some("error")).then_some(trouble),
            status,
            battery: battery.and_then(|level| percent(level.parse().ok()?)),
            charge: self.word("BatteryStateAttribute/status"),
            // `false` is what it says as long as it does not know.
            dock: self
                .word("DockStatusStateAttribute/status")
                .filter(|word| word != "false"),
            fan: self.word("FanSpeedControlCapability/preset"),
            water: self.word("WaterUsageControlCapability/preset"),
            mode: self.word("OperationModeControlCapability/preset"),
            attachments: of("AttachmentStateAttribute")
                .filter_map(|(kind, value)| Some((kind, value.parse().ok()?)))
                .collect(),
            dock_parts: of("DockComponentStateAttribute").collect(),
        }
    }

    fn told(&self, can: &Can) -> Told {
        let parts = can.parts.iter().filter_map(|(part, unit)| {
            let left = self.number(&format!("ConsumableMonitoringCapability/{}", part.word()))?;
            // Homie has no minutes, so they come as seconds.
            let left = match unit {
                Unit::Percent => left,
                Unit::Minutes => left / 60,
            };
            Some((part.clone(), u32::try_from(left).ok()?))
        });
        let events: Option<Fields<String, Value>> = self.json("ValetudoEvents/valetudo_events");
        Told {
            parts: parts.collect(),
            area: self.number("CurrentStatisticsCapability/area"),
            time: self.number("CurrentStatisticsCapability/time"),
            quiet: None,
            carpet: match self.value("CarpetModeControlCapability/enabled") {
                Some("ON") => Some(true),
                Some("OFF") => Some(false),
                _ => None,
            },
            is_bin_full: events.map(|events| is_bin_full(events.values())),
        }
    }
}

/// Whether `word` has the form of the ids that Valetudo makes: several words with
/// a capital each, `HappyRedOtter`.
fn is_made_up(word: &str) -> bool {
    let capitals = word.bytes().filter(u8::is_ascii_uppercase).count();
    word.bytes().all(|byte| byte.is_ascii_alphabetic())
        && word.starts_with(|first: char| first.is_ascii_uppercase())
        && (2..word.len() / 2).contains(&capitals)
}

/// The map in `payload`: the same text as at the address, made smaller.
fn map(payload: &[u8]) -> Result<Map, String> {
    let mut text = Vec::new();
    let longest = u64::try_from(LONGEST_MAP).unwrap_or(u64::MAX);
    // One more than is allowed, to see that it is too long.
    let mut unpacked = ZlibDecoder::new(payload).take(longest.saturating_add(1));
    let read = unpacked.read_to_end(&mut text);
    read.map_err(|error| error.to_string())?;
    Map::read(&text)
}

/// All robots of a broker.
pub struct Broker {
    prefix: String,
    robots: BTreeMap<String, Heard>,
    /// Those that have said something the home does not know yet.
    changed: BTreeSet<String>,
    filters: BTreeSet<String>,
    /// What nobody has to listen to any more.
    done_with: Vec<String>,
    is_said_full: bool,
}

impl Broker {
    pub fn new(prefix: &str) -> Self {
        Self {
            filters: BTreeSet::from([format!("{prefix}/+/{KIND}")]),
            prefix: prefix.to_owned(),
            robots: BTreeMap::new(),
            done_with: Vec::new(),
            changed: BTreeSet::new(),
            is_said_full: false,
        }
    }

    /// Take in a message. Returns what to listen to besides from now on.
    fn hear(&mut self, message: &Message) -> Vec<String> {
        let topic = message.topic.strip_prefix(&self.prefix);
        let topic = topic.and_then(|topic| topic.strip_prefix('/'));
        let Some((name, below)) = topic.and_then(|topic| topic.split_once('/')) else {
            return Vec::new();
        };
        if !is_id(name) || (!self.robots.contains_key(name) && !self.has_room()) {
            return Vec::new();
        }
        let robot = self.robots.entry(name.to_owned()).or_default();
        if below == MAP {
            match map(&message.payload) {
                Ok(map) => robot.map = Some(Arc::new(map)),
                Err(error) => {
                    tracing::debug!(target: "cave_home_vacuum", "a map is not understood: {error}");
                    return Vec::new();
                }
            }
        } else {
            let value = std::str::from_utf8(&message.payload).ok();
            let value = value.filter(|value| value.len() <= LONGEST);
            let has_room = value.is_some_and(|value| robot.has_room(below, value));
            match value {
                Some(value) if !value.is_empty() && has_room => {
                    let before = robot.values.insert(below.to_owned(), value.to_owned());
                    if before.as_deref() == Some(value) {
                        return Vec::new();
                    }
                }
                Some(_) => drop(robot.values.remove(below)),
                None => return Vec::new(),
            }
            robot.look();
            if below == "$state" && !robot.is_there {
                // It says where it is only after it has said that it is back
                // (`backend/lib/mqtt/MqttController.js`). Until then the broker
                // has the address from before, and another one can be there now.
                robot.values.remove(IPS);
            }
        }
        self.changed.insert(name.to_owned());
        match below {
            KIND => self.listen_to(name, FIRST.map(str::to_owned)),
            "$nodes" => {
                let nodes = self.robots.get(name).map(Heard::nodes).unwrap_or_default();
                let filters = nodes.iter().flat_map(|node| {
                    let below = self::below(node).iter();
                    below.map(move |below| format!("{node}/{below}"))
                });
                self.listen_to(name, filters)
            }
            _ => Vec::new(),
        }
    }

    /// Which of these `filters` below the robot `name` are new.
    fn listen_to(&mut self, name: &str, filters: impl IntoIterator<Item = String>) -> Vec<String> {
        let filters = filters.into_iter();
        let filters = filters.map(|below| format!("{}/{name}/{below}", self.prefix));
        let mut new = Vec::new();
        for filter in filters {
            if self.filters.insert(filter.clone()) {
                new.push(filter);
            }
        }
        new
    }

    /// Nobody has to hear of `others` any more.
    fn leave_alone(&mut self, others: &BTreeMap<String, Heard>) {
        let topics = others.keys().map(|name| format!("{}/{name}/", self.prefix));
        let topics: Vec<String> = topics.collect();
        self.filters.retain(|filter| {
            let is_theirs = topics.iter().any(|topic| filter.starts_with(topic));
            if is_theirs {
                self.done_with.push(filter.clone());
            }
            !is_theirs
        });
    }

    /// Whether another robot can be taken in. If not, the log says so once.
    fn has_room(&mut self) -> bool {
        if self.robots.len() >= MOST_ROBOTS {
            // What has turned out to be none does not take the place of one.
            let (robots, others) = std::mem::take(&mut self.robots)
                .into_iter()
                .partition(|(_, robot)| robot.value(KIND) == Some(OURS));
            self.robots = robots;
            self.leave_alone(&others);
        }
        let has_room = self.robots.len() < MOST_ROBOTS;
        if !has_room && !std::mem::replace(&mut self.is_said_full, true) {
            tracing::warn!(
                target: "cave_home_vacuum",
                "your home has room for {MOST_ROBOTS} robot vacuums, and all of it is taken; any \
                 further one is left out"
            );
        }
        has_room
    }

    /// What the home has to know now.
    fn news(&mut self, publisher: &Publisher) -> Vec<News> {
        let changed = std::mem::take(&mut self.changed);
        let news = changed.iter().filter_map(|name| {
            let robot = self.robots.get(name)?;
            let topic = format!("{}/{name}", self.prefix);
            let facts = robot
                .is_there
                .then(|| Box::new(robot.facts(&self.prefix, name)));
            Some(News::Heard {
                id: WayId::Broker(topic.clone()),
                way: Way::Broker {
                    publisher: publisher.clone(),
                    topic,
                },
                facts,
            })
        });
        news.collect()
    }

    /// Listen on `client` until the broker ends.
    pub async fn run(mut self, mut client: LocalClient, pace: Pace, home: mpsc::Sender<News>) {
        let publisher = client.publisher();
        for filter in &self.filters {
            if client.subscribe(filter).await.is_err() {
                return;
            }
        }
        // A robot says many things at once. The home hears of them together.
        let mut tell_at = None;
        loop {
            let message = tokio::select! {
                message = client.next() => message,
                () = until(tell_at) => {
                    tell_at = None;
                    for news in self.news(&publisher) {
                        let _ = home.send(news).await;
                    }
                    continue;
                }
            };
            let Some(message) = message else { break };
            let new = self.hear(&message);
            let filters = if message.missed > 0 {
                // What was retained comes once more.
                self.filters.iter().cloned().collect()
            } else {
                new
            };
            for filter in std::mem::take(&mut self.done_with) {
                if let Err(error) = client.unsubscribe(&filter).await {
                    tracing::debug!(target: "cave_home_vacuum", "{filter}: {error}");
                }
            }
            for filter in filters {
                if let Err(error) = client.subscribe(&filter).await {
                    tracing::debug!(target: "cave_home_vacuum", "{filter}: {error}");
                }
            }
            if !self.changed.is_empty() {
                tell_at.get_or_insert_with(|| Instant::now() + pace.settling);
            }
        }
        // The broker has ended, and nobody hears anything of the robots.
        for robot in self.robots.values_mut() {
            robot.is_there = false;
        }
        self.changed = self.robots.keys().cloned().collect();
        for news in self.news(&publisher) {
            let _ = home.send(news).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_takes_the_room_of_the_one_before() {
        let mut robot = Heard::default();
        let half = "x".repeat(ROOM / 2);
        assert!(robot.has_room("a", &half));
        robot.values.insert("a".to_owned(), half.clone());
        // The names of the topics count as well.
        assert!(!robot.has_room("b", &half));
        assert!(robot.has_room("b", "short"));
        assert!(robot.has_room("a", &half));
    }
}
