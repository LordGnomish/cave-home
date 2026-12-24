// SPDX-License-Identifier: Apache-2.0
//! The groups of a home, read from the sections of its `configuration.yaml`.

use crate::combine::old::Old;
use crate::combine::{Calculation, Mode, Sensor};
use crate::messages::Messages;
use crate::nested::{MOST, Nested};
use cave_home_configuration::{Block, Expected, Field, Findings, Node, Place, Value};
use cave_home_core::util::slugify;
use cave_home_hub::units::{Units, is_known};
use std::collections::{BTreeMap, BTreeSet};

/// The platform that a group has in the section of its kind.
pub const PLATFORM: &str = "group";

/// The groups of a home: made of the sections of a file, for
/// [`Groups::start`](crate::Groups::start).
#[derive(Debug, Clone, Default)]
pub struct Config {
    pub(crate) things: Vec<Thing>,
    pub(crate) messages: Vec<Messages>,
    /// The sections of which nobody knows what is in them.
    pub(crate) not_read: BTreeSet<String>,
    /// Where each group stands in the file.
    places: BTreeMap<String, Place>,
}

/// One of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thing {
    pub domain: &'static str,
    /// What tells it from the others of its domain for ever.
    pub key: String,
    /// What its id is made of, behind the point.
    pub object_id: String,
    pub name: String,
    pub icon: Option<String>,
    /// Their ids, in the order of the file.
    pub members: Vec<String>,
    pub kind: Kind,
}

/// What it is a group of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Of anything.
    Old(Old),
    Light(Mode),
    Switch(Mode),
    Binary {
        mode: Mode,
        device_class: Option<String>,
    },
    /// Blinds, and what they are (`device_class`).
    Cover(Option<&'static str>),
    Valve,
    Fan,
    Lock,
    MediaPlayer,
    Button,
    Event,
    Sensor(Sensor),
}

/// What there is to know about the groups of one domain.
struct Domain {
    name: &'static str,
    /// What a message calls one of them.
    what: &'static str,
    /// Its name if nobody gives it one.
    usual_name: &'static str,
    /// The domains its members can have.
    members: &'static [&'static str],
    /// What its members are called, for a message.
    such_as: &'static str,
}

const fn domain(
    name: &'static str,
    what: &'static str,
    usual_name: &'static str,
    members: &'static [&'static str],
    such_as: &'static str,
) -> Domain {
    Domain {
        name,
        what,
        usual_name,
        members,
        such_as,
    }
}

const DOMAINS: [Domain; 11] = [
    domain(
        "binary_sensor",
        "a group of things that are on or off",
        "Binary Sensor Group",
        &["binary_sensor"],
        "names such as `binary_sensor.window`",
    ),
    domain(
        "button",
        "a group of buttons",
        "Button group",
        &["button"],
        "names such as `button.bell`",
    ),
    domain(
        "cover",
        "a group of blinds",
        "Cover Group",
        &["cover"],
        "names such as `cover.kitchen`",
    ),
    domain(
        "event",
        "a group of events",
        "Event group",
        &["event"],
        "names such as `event.remote`",
    ),
    domain(
        "fan",
        "a group of fans",
        "Fan Group",
        &["fan"],
        "names such as `fan.bathroom`",
    ),
    domain(
        "light",
        "a group of lights",
        "Light Group",
        &["light"],
        "names such as `light.hall`",
    ),
    domain(
        "lock",
        "a group of locks",
        "Lock Group",
        &["lock"],
        "names such as `lock.front_door`",
    ),
    domain(
        "media_player",
        "a group of players",
        "Media Group",
        &["media_player"],
        "names such as `media_player.kitchen`",
    ),
    domain(
        "sensor",
        "a group of sensors",
        "Sensor Group",
        &["sensor", "number", "input_number"],
        "names such as `sensor.kitchen`, `number.limit` or `input_number.limit`",
    ),
    domain(
        "switch",
        "a group of switches",
        "Switch Group",
        &["switch"],
        "names such as `switch.pump`",
    ),
    domain(
        "valve",
        "a group of valves",
        "Valve Group",
        &["valve"],
        "names such as `valve.garden`",
    ),
];

/// The sections in which a group can stand besides `group` and `notify`.
#[must_use]
pub fn sections() -> [&'static str; 11] {
    DOMAINS.each_ref().map(|domain| domain.name)
}

/// The platform of `item`, one thing in the section of a kind.
#[must_use]
pub fn platform(item: &Node) -> Option<&str> {
    item.field("platform")?.to_text().ok()
}

/// What a group of blinds can be of (`device_class`).
const BLINDS: [&str; 10] = [
    "awning", "blind", "curtain", "damper", "door", "garage", "gate", "shade", "shutter", "window",
];

/// What something is that is on or off (`device_class`).
const ON_OR_OFF: [&str; 29] = [
    "battery",
    "battery_charging",
    "carbon_monoxide",
    "cold",
    "connectivity",
    "door",
    "garage_door",
    "gas",
    "glass_break",
    "heat",
    "light",
    "lock",
    "moisture",
    "motion",
    "moving",
    "occupancy",
    "opening",
    "plug",
    "power",
    "presence",
    "problem",
    "running",
    "safety",
    "smoke",
    "sound",
    "tamper",
    "update",
    "vibration",
    "window",
];

const STATE_CLASSES: [&str; 4] = [
    "measurement",
    "measurement_angle",
    "total",
    "total_increasing",
];

impl Config {
    /// Whether there is nothing in it, and nothing that nobody could read.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.things.is_empty() && self.messages.is_empty() && self.not_read.is_empty()
    }

    /// The ids that the groups have in a home without others, `group.family` say.
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        self.things.iter().map(Thing::id).collect()
    }

    /// This and what is in `other`, which has been read from other sections.
    #[must_use]
    pub fn and(mut self, mut other: Self) -> Self {
        for mut thing in other.things {
            if let Kind::Old(old) = &mut thing.kind {
                old.order = self.count_of_old();
            }
            self.things.push(thing);
        }
        self.messages.append(&mut other.messages);
        self.not_read.append(&mut other.not_read);
        self.places.append(&mut other.places);
        self
    }

    /// Nobody could read `section`, `light` say. The groups that the home has of
    /// it are not removed: they may be there again when somebody has corrected
    /// that.
    pub fn is_not_read(&mut self, section: impl Into<String>) {
        self.not_read.insert(section.into());
    }

    fn count_of_old(&self) -> usize {
        let is_old = |thing: &&Thing| matches!(thing.kind, Kind::Old(_));
        self.things.iter().filter(is_old).count()
    }

    /// All of a section has been read: tells `found` what is wrong with its groups
    /// together, also with those of `others`, which are of other sections. Nobody
    /// can find out what one is that is in itself, and there is an end to how many
    /// can be in one another.
    pub fn finish(&self, others: &Self, found: &Findings) {
        let mut nested = Nested::default();
        for config in [self, others] {
            for thing in &config.things {
                nested.add(thing.id(), thing.members.clone());
            }
            for one in &config.messages {
                nested.add(one.id(), one.members());
            }
        }
        let tell = |id: &str, what: String| {
            if let Some(place) = self.places.get(id) {
                found.problem(place, what);
            }
        };
        let circles: BTreeSet<&str> = nested.circles().into_iter().collect();
        // Of messages that go round, the last one in the file is told.
        let mut before = Nested::default();
        for one in &self.messages {
            let id = one.id();
            before.add(id.clone(), one.members());
            if circles.contains(id.as_str()) && before.is_in_itself(&id) {
                let what = format!("`{id}` writes to itself, perhaps through another group");
                tell(&id, what);
            }
        }
        for thing in &self.things {
            let id = thing.id();
            if circles.contains(id.as_str()) {
                let what = format!("`{id}` is in itself, perhaps through another group");
                tell(&id, what);
            }
        }
        for id in nested.first_too_many() {
            let what = format!(
                "`{id}` is the outermost of more than {MOST} groups in one another; a home takes \
                 {MOST} at most"
            );
            tell(&id, what);
        }
    }

    /// Reads the section `group:` in `nodes`. What is wrong is told to `found`,
    /// and then there is nothing to be made of this.
    pub fn read_groups(&mut self, nodes: &[&Node], found: &Findings) {
        for node in nodes {
            let entries = match &node.value {
                Value::Fields(entries) => entries.as_slice(),
                Value::Nothing => &[],
                Value::List(items) if items.is_empty() => &[],
                _ => {
                    let what = "below `group:` belong names, each with a colon";
                    found.problem(&node.place, what);
                    continue;
                }
            };
            for entry in entries {
                self.read_old(entry, found);
            }
        }
    }

    fn read_old(&mut self, entry: &Field, found: &Findings) {
        let key = slugify(&entry.name);
        if key.is_empty() {
            let what = "the name of a group needs a letter or a digit";
            found.problem(&entry.place, what);
            return;
        }
        let id = format!("{PLATFORM}.{key}");
        if self.places.contains_key(&id) {
            let what = format!("there is a group `{key}` already");
            found.problem(&entry.place, what);
            return;
        }
        let mut thing = Thing {
            domain: PLATFORM,
            object_id: key.clone(),
            name: entry.name.clone(),
            key,
            icon: None,
            members: Vec::new(),
            kind: Kind::Old(Old {
                mode: Mode::Any,
                words: None,
                order: self.count_of_old(),
                is_made: false,
            }),
        };
        let such_as = "names such as `light.hall`";
        if matches!(entry.value.value, Value::Fields(_)) {
            let Some(block) = entry.value.block("a group", found) else {
                return;
            };
            if let Some(entities) = block.field("entities") {
                thing.members = members(&entities.value, &[], such_as, found);
            }
            if let Some(name) = name(&block) {
                thing.name = name;
            }
            thing.icon = icon(&block);
            if let Kind::Old(old) = &mut thing.kind {
                old.mode = mode(&block);
            }
            block.finish();
        } else {
            thing.members = members(&entry.value, &[], such_as, found);
        }
        self.places.insert(id, entry.place.clone());
        self.things.push(thing);
    }

    /// Reads `item`, one thing of the platform `group` in the section `section`:
    /// one of [`sections`].
    pub fn read_platform(&mut self, section: &str, item: &Node, found: &Findings) {
        let Some(domain) = DOMAINS.iter().find(|domain| domain.name == section) else {
            return;
        };
        let Some(block) = item.block(domain.what, found) else {
            return;
        };
        let _ = block.field("platform");
        let entities = block.needed("entities", |node| Ok(node.clone()));
        let entities = entities.map(|node| members(&node, domain.members, domain.such_as, found));
        let kind = kind(domain.name, &block);
        let given = name(&block);
        let icon = icon(&block);
        let unique_id = block.take("unique_id", text);
        block.unused(&["entity_namespace", "scan_interval"]);
        let place = block.place().clone();
        block.finish();
        let (Some(members), Some(kind)) = (entities, kind) else {
            return;
        };
        let name = given.unwrap_or_else(|| match &kind {
            Kind::Sensor(sensor) => {
                let all = Calculation::ALL.iter();
                let mut words = all.filter(|(_, one)| *one == sensor.calculation);
                let word = words.next().map_or("", |(word, _)| word);
                format!("Sensor group {word}")
            }
            _ => domain.usual_name.to_owned(),
        });
        let object_id = slugify(&name);
        let is_there = |key: &str| {
            let mut own = self.things.iter().filter(|one| one.domain == domain.name);
            own.any(|one| one.key == key)
        };
        let key = if let Some(id) = unique_id {
            if is_there(&id) {
                let what = format!("there is another one with the `unique_id` `{id}` already");
                found.problem(&place, what);
                return;
            }
            id
        } else {
            // Its name tells it from the others, and its place from those with
            // the same name.
            let named = format!("name {object_id}");
            let mut others = (2..).map(|number| format!("{named} {number}"));
            if is_there(&named) {
                others.find(|key| !is_there(key)).unwrap_or(named)
            } else {
                named
            }
        };
        let thing = Thing {
            domain: domain.name,
            key,
            object_id,
            name,
            icon,
            members,
            kind,
        };
        self.places.entry(thing.id()).or_insert(place);
        self.things.push(thing);
    }

    /// Reads `item`, one thing of the platform `group` in the section `notify`:
    /// an action that writes to several people.
    pub fn read_messages(&mut self, item: &Node, found: &Findings) {
        if let Some(messages) = Messages::read(item, found) {
            if self.messages.iter().any(|one| one.name == messages.name) {
                let what = format!("there is another `notify.{}` already", messages.name);
                found.problem(&item.place, what);
                return;
            }
            self.places.insert(messages.id(), item.place.clone());
            self.messages.push(messages);
        }
    }
}

impl Thing {
    /// The id it has in a home without others. One that is called like something
    /// in it, a lamp say, leaves the id to that.
    pub fn id(&self) -> String {
        format!("{}.{}", self.domain, self.new_object_id())
    }

    /// What is behind the point in the id of a new one.
    pub fn new_object_id(&self) -> String {
        let id = format!("{}.{}", self.domain, self.object_id);
        if self.domain != PLATFORM && self.members.contains(&id) {
            format!("{}_2", self.object_id)
        } else {
            self.object_id.clone()
        }
    }
}

fn text(node: &Node) -> Result<String, Expected> {
    let text = node.to_text()?.trim();
    if text.is_empty() {
        return Err(Expected::Text);
    }
    Ok(text.to_owned())
}

fn name(block: &Block<'_>) -> Option<String> {
    block.take("name", text)
}

fn icon(block: &Block<'_>) -> Option<String> {
    block.take("icon", |node| {
        let icon = text(node)?;
        let expected = Expected::Said("a picture such as `mdi:lamp`");
        icon.contains(':').then_some(icon).ok_or(expected)
    })
}

/// The word in `node` for what something is, in small letters.
fn class(
    node: &Node,
    is_known: impl Fn(&str) -> bool,
    such_as: &'static str,
) -> Result<String, Expected> {
    let word = text(node).map_err(|_| Expected::Said(such_as))?;
    let word = word.to_lowercase();
    let is_known = is_known(&word);
    is_known.then_some(word).ok_or(Expected::Said(such_as))
}

fn mode(block: &Block<'_>) -> Mode {
    match block.take("all", Node::to_bool) {
        Some(true) => Mode::All,
        _ => Mode::Any,
    }
}

/// The ids in `node`: a list, or a text with commas. Without `domains` they can
/// be of any.
fn members(node: &Node, domains: &[&str], such_as: &'static str, found: &Findings) -> Vec<String> {
    let is_id = |id: &str| {
        let (domain, object_id) = id.split_once('.').unwrap_or_default();
        let is_part = |part: &str| !part.is_empty() && slugify(part) == part;
        is_part(domain) && is_part(object_id) && (domains.is_empty() || domains.contains(&domain))
    };
    let mut ids = Vec::new();
    for item in node.items() {
        let read = |item: &Node| {
            let words = item.to_text().map_err(|_| Expected::Said(such_as))?;
            let words = words.split(',').map(|word| word.trim().to_lowercase());
            let words: Vec<String> = words.collect();
            let is_right = words.iter().all(|word| is_id(word));
            is_right.then_some(words).ok_or(Expected::Said(such_as))
        };
        ids.extend(found.value("entities", item, read).unwrap_or_default());
    }
    ids
}

fn kind(domain: &str, block: &Block<'_>) -> Option<Kind> {
    Some(match domain {
        "light" => Kind::Light(mode(block)),
        "switch" => Kind::Switch(mode(block)),
        "binary_sensor" => Kind::Binary {
            mode: mode(block),
            device_class: block.take("device_class", |node| {
                let such_as = "a kind of what is on or off, such as `window`";
                class(node, |word| ON_OR_OFF.contains(&word), such_as)
            }),
        },
        "cover" => {
            let device_class = block.take("device_class", |node| node.to_word(&BLINDS));
            Kind::Cover(device_class)
        }
        "valve" => Kind::Valve,
        "fan" => Kind::Fan,
        "lock" => Kind::Lock,
        "media_player" => Kind::MediaPlayer,
        "button" => Kind::Button,
        "event" => Kind::Event,
        _ => {
            let words = Calculation::ALL.map(|(word, _)| word);
            let word = block.needed("type", |node| node.to_word(&words));
            let device_class = block.take("device_class", |node| {
                class(node, is_known, "a kind of sensor, such as `temperature`")
            });
            let units = device_class.as_deref().and_then(Units::of);
            let unit = block.take("unit_of_measurement", |node| {
                let unit = text(node)?;
                let expected = Expected::Said("a unit that goes with its `device_class`");
                let fits = units.is_none_or(|units| units.has(&unit));
                fits.then_some(unit).ok_or(expected)
            });
            let state_class = block.take("state_class", |node| node.to_word(&STATE_CLASSES));
            let without_others = block.take("ignore_non_numeric", Node::to_bool);
            let word = word?;
            let calculation = Calculation::ALL.iter().find(|(name, _)| *name == word)?.1;
            Kind::Sensor(Sensor {
                calculation,
                without_others: without_others.unwrap_or_default(),
                unit,
                device_class,
                state_class: state_class.map(str::to_owned),
            })
        }
    })
}
