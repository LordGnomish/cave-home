// SPDX-License-Identifier: Apache-2.0
//! What is known of a robot, whichever way it was heard: who it is, what it can
//! do, how it is, and what there is to clean.
//!
//! The words are those of Valetudo (<https://github.com/Hypfer/Valetudo>,
//! Apache-2.0, `backend/lib/entities` and `backend/lib/core/capabilities`).

use super::map::Map;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// How many rooms, parts and other things of one robot are looked at.
pub const MOST: usize = 128;

/// The longest name that the home shows.
const LONGEST_NAME: usize = 64;

/// `text` in one line and not longer than a name. `None` if nothing is left.
pub fn one_line(text: &str) -> Option<String> {
    let printable = |letter: char| if letter.is_control() { ' ' } else { letter };
    let line: String = text.chars().map(printable).collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = line.chars().take(LONGEST_NAME).collect();
    let short = short.trim_end();
    (!short.is_empty()).then(|| short.to_owned())
}

/// What tells one robot from all others.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ids {
    /// The id that Valetudo makes from the hardware (`systemId`). It is only
    /// known of a robot that was reached by its address.
    pub system: Option<String>,
    /// Where it is on a broker, `valetudo/HappyOtter` say.
    pub topic: Option<String>,
}

/// An id as Valetudo makes them. It becomes a part of the ids in the home, so
/// it has to be a plain word.
pub fn is_id(text: &str) -> bool {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
    (1..=LONGEST_NAME).contains(&text.len()) && text.bytes().all(is_plain)
}

/// What it says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct About {
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    /// What the household calls it, if it does.
    pub name: Option<String>,
    pub version: Option<String>,
}

/// Something that wears out or fills up: its kind and which one of them it is
/// (`ValetudoConsumable`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Part {
    pub kind: String,
    /// `none` if there is only one.
    pub which: String,
}

impl Part {
    pub fn new(kind: &str, which: Option<&str>) -> Option<Self> {
        let which = which.unwrap_or("none");
        (is_id(kind) && is_id(which)).then(|| Self {
            kind: kind.to_owned(),
            which: which.to_owned(),
        })
    }

    /// Its word in a unique id and in a topic: `brush-main`.
    pub fn word(&self) -> String {
        if self.which == "none" {
            self.kind.clone()
        } else {
            format!("{}-{}", self.kind, self.which)
        }
    }

    /// The part with this [`word`](Self::word).
    pub fn from_word(word: &str) -> Option<Self> {
        word.split_once('-').map_or_else(
            || Self::new(word, None),
            |(kind, which)| Self::new(kind, Some(which)),
        )
    }
}

/// How much is left of a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Percent,
    Minutes,
}

/// Something that a robot can do or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ability {
    /// Start, stop, pause and go home.
    Control,
    Locate,
    Rooms,
    /// Clean the rooms in the order in which they are named.
    InOrder,
    Zones,
    GoTo,
    /// Say how much it has cleaned.
    Area,
    /// Say how long it took.
    Time,
    Quiet,
    Carpet,
    EmptyDock,
    WashMop,
    DryMop,
}

/// What it can do. All of it comes from the capabilities it names.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Can {
    pub abilities: BTreeSet<Ability>,
    /// The words it knows for each of them, none if it cannot be set.
    pub fan: Vec<String>,
    pub water: Vec<String>,
    pub mode: Vec<String>,
    /// How often it goes over a room at most in one order. `None` if it has
    /// not said.
    pub rounds: Option<u32>,
    pub parts: BTreeMap<Part, Unit>,
    /// What can be put in and taken out (`AttachmentStateAttribute`).
    pub attachments: BTreeSet<String>,
    /// What its dock has (`DockComponentStateAttribute`).
    pub dock_parts: BTreeSet<String>,
}

impl Can {
    pub fn has(&self, ability: Ability) -> bool {
        self.abilities.contains(&ability)
    }
}

/// What is the matter with it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Trouble {
    pub message: String,
    pub subsystem: String,
}

/// How it is, from the attributes of its state. What it has not said is not
/// there.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Says {
    /// `docked`, `cleaning` and so on (`StatusStateAttribute`).
    pub status: Option<String>,
    pub trouble: Option<Trouble>,
    /// In percent.
    pub battery: Option<u8>,
    /// `charging`, `discharging`, `charged` or `none`.
    pub charge: Option<String>,
    /// What its dock does (`DockStatusStateAttribute`).
    pub dock: Option<String>,
    pub fan: Option<String>,
    pub water: Option<String>,
    pub mode: Option<String>,
    pub attachments: BTreeMap<String, bool>,
    pub dock_parts: BTreeMap<String, String>,
}

/// A time of day, in UTC as Valetudo keeps them: minutes after midnight.
pub type Minutes = u16;

/// When it is to be quiet (`ValetudoDNDConfiguration`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quiet {
    pub is_on: bool,
    pub from: Minutes,
    pub until: Minutes,
}

/// What it only says when it is asked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Told {
    pub parts: BTreeMap<Part, u32>,
    /// What it has cleaned this time or the last time, in cm².
    pub area: Option<u64>,
    /// How long it took, in seconds.
    pub time: Option<u64>,
    pub quiet: Option<Quiet>,
    pub carpet: Option<bool>,
    /// Whether it has said that its bin is full and nobody has looked yet.
    pub is_bin_full: Option<bool>,
}

/// A room on its map (`ValetudoMapSegment`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub id: String,
    pub name: Option<String>,
}

impl Room {
    pub fn new(id: &str, name: Option<&str>) -> Option<Self> {
        let name = name.and_then(one_line);
        is_id(id).then(|| Self {
            // A room without a name has its number for one in some places.
            name: name.filter(|name| name != id),
            id: id.to_owned(),
        })
    }

    /// What a person calls it: its name, or its number.
    pub fn shown(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

/// Everything that one way to a robot tells about it.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub ids: Ids,
    pub about: About,
    pub can: Can,
    pub says: Says,
    pub told: Told,
    pub rooms: Vec<Room>,
    pub map: Option<Arc<Map>>,
    /// Where it can be reached besides, as it says itself.
    pub addresses: Vec<std::net::IpAddr>,
    /// Whether this is all it can do. Otherwise it may be more, and nothing is
    /// taken out of the home because it is missing here.
    pub is_complete: bool,
}

/// The attributes of a state as they come over the wire. What is not known
/// here is left out one by one, not the whole message.
#[derive(Deserialize)]
struct Attribute {
    #[serde(rename = "__class", default)]
    class: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    flag: Option<String>,
    #[serde(default)]
    level: Option<f64>,
    #[serde(default)]
    attached: Option<bool>,
    #[serde(default)]
    error: Option<Error>,
}

#[derive(Deserialize)]
pub struct Error {
    #[serde(default)]
    message: String,
    #[serde(default)]
    subsystem: String,
}

impl Error {
    pub fn into_trouble(self) -> Trouble {
        Trouble {
            message: one_line(&self.message).unwrap_or_default(),
            subsystem: self.subsystem,
        }
    }
}

/// A percentage, rounded and within its limits.
pub fn percent(level: f64) -> Option<u8> {
    let level = level.clamp(0.0, 100.0).round();
    format!("{level:.0}").parse().ok()
}

impl Says {
    /// From the list of attributes. What does not look like an attribute is
    /// left out.
    pub fn from_attributes(attributes: Vec<Value>) -> Self {
        let mut says = Self::default();
        for attribute in attributes.into_iter().take(MOST) {
            if let Ok(attribute) = serde_json::from_value(attribute) {
                says.take(attribute);
            }
        }
        says
    }

    fn take(&mut self, attribute: Attribute) {
        let kind = attribute.kind.filter(|kind| is_id(kind));
        let word = attribute.value.as_str().filter(|word| is_id(word));
        let word = word.map(str::to_owned);
        match (attribute.class.as_str(), kind) {
            ("StatusStateAttribute", _) => {
                let is_trouble = word.as_deref() == Some("error");
                let trouble = attribute.error.map(Error::into_trouble);
                self.trouble = is_trouble.then(|| trouble.unwrap_or_default());
                self.status = word;
            }
            ("BatteryStateAttribute", _) => {
                self.battery = attribute.level.and_then(percent);
                self.charge = attribute.flag;
            }
            ("DockStatusStateAttribute", _) => self.dock = word,
            ("AttachmentStateAttribute", Some(kind)) => {
                if let Some(attached) = attribute.attached {
                    self.attachments.insert(kind, attached);
                }
            }
            ("DockComponentStateAttribute", Some(kind)) => {
                if let Some(word) = word {
                    self.dock_parts.insert(kind, word);
                }
            }
            ("PresetSelectionStateAttribute", Some(kind)) => match kind.as_str() {
                "fan_speed" => self.fan = word,
                "water_grade" => self.water = word,
                "operation_mode" => self.mode = word,
                _ => {}
            },
            _ => {}
        }
    }

    /// Whether it is on its way through the home.
    pub fn is_busy(&self) -> bool {
        let status = self.status.as_deref();
        matches!(
            status,
            Some("cleaning" | "returning" | "manual_control" | "moving")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn says(attributes: &Value) -> Says {
        Says::from_attributes(attributes.as_array().cloned().unwrap_or_default())
    }

    #[test]
    fn a_state_is_read_attribute_by_attribute() {
        let says = says(&json!([
            {"__class": "StatusStateAttribute", "value": "error", "flag": "none", "error": {
                "severity": {"kind": "transient", "level": "error"}, "subsystem": "motors",
                "message": "Main brush\njammed", "vendorErrorCode": "5"}},
            {"__class": "BatteryStateAttribute", "level": 71.6, "flag": "discharging"},
            {"__class": "AttachmentStateAttribute", "type": "mop", "attached": false},
            {"__class": "DockComponentStateAttribute", "type": "dustbag", "value": "full"},
            {"__class": "DockStatusStateAttribute", "value": "drying"},
            {"__class": "PresetSelectionStateAttribute", "type": "fan_speed", "value": "max"},
            {"__class": "PresetSelectionStateAttribute", "type": "water_grade", "value": "low"},
            {"__class": "PresetSelectionStateAttribute", "type": "operation_mode", "value": "mop"},
        ]));
        let expected = Says {
            status: Some("error".to_owned()),
            trouble: Some(Trouble {
                message: "Main brush jammed".to_owned(),
                subsystem: "motors".to_owned(),
            }),
            battery: Some(72),
            charge: Some("discharging".to_owned()),
            dock: Some("drying".to_owned()),
            fan: Some("max".to_owned()),
            water: Some("low".to_owned()),
            mode: Some("mop".to_owned()),
            attachments: BTreeMap::from([("mop".to_owned(), false)]),
            dock_parts: BTreeMap::from([("dustbag".to_owned(), "full".to_owned())]),
        };
        assert_eq!(says, expected);
    }

    #[test]
    fn what_is_odd_is_left_out_and_the_rest_is_not() {
        let says = says(&json!([
            7, null, "text", {}, {"__class": 5},
            {"__class": "SomethingNewStateAttribute", "value": {"a": [1]}},
            {"__class": "BatteryStateAttribute", "level": 400},
            {"__class": "StatusStateAttribute", "value": ["docked"]},
            {"__class": "AttachmentStateAttribute", "type": "a b/#", "attached": true},
            {"__class": "DockStatusStateAttribute", "value": "idle"},
        ]));
        assert_eq!(says.battery, Some(100));
        assert_eq!(says.dock.as_deref(), Some("idle"));
        assert_eq!((says.status, says.attachments.len()), (None, 0));
    }

    #[test]
    fn a_long_list_has_an_end() {
        let many = (0..1000).map(|number| {
            json!({"__class": "AttachmentStateAttribute", "type": format!("a{number}"), "attached": true})
        });
        let says = Says::from_attributes(many.collect());
        assert_eq!(says.attachments.len(), MOST);
    }

    /// An error without a word about it is one all the same, and what was said
    /// with another status is not the matter any more.
    #[test]
    fn trouble_goes_with_the_status() {
        let error = json!([{"__class": "StatusStateAttribute", "value": "error"}]);
        assert_eq!(says(&error).trouble, Some(Trouble::default()));
        let error = json!({"message": "Low battery", "subsystem": "power"});
        let docked =
            json!([{"__class": "StatusStateAttribute", "value": "docked", "error": error}]);
        assert_eq!(says(&docked).trouble, None);
    }

    #[test]
    fn a_part_and_its_word_are_the_same() {
        for word in ["filter", "brush-side_right", "cleaning-sensor"] {
            let part = Part::from_word(word);
            assert_eq!(part.map(|part| part.word()).as_deref(), Some(word));
        }
        assert_eq!(Part::from_word("brush-none"), Part::new("brush", None));
        assert_eq!(Part::from_word("a/b"), None);
    }

    #[test]
    fn names_are_one_line() {
        assert_eq!(
            one_line(" Robbie\r\n the\tthird "),
            Some("Robbie the third".to_owned())
        );
        assert_eq!(one_line("\u{0}\n"), None);
        assert_eq!(
            one_line(&"ş".repeat(500)).map(|name| name.chars().count()),
            Some(64)
        );
        let room = Room::new("17", Some("17"));
        assert_eq!(
            room.map(|room| (room.name.clone(), room.shown().to_owned())),
            Some((None, "17".to_owned()))
        );
    }
}
