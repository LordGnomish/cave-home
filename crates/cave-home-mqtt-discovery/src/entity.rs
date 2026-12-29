// SPDX-License-Identifier: Apache-2.0
//! An announced thing: one of the kinds, with what all of them have in
//! common: whether it is there, attributes of its own, a name and a device
//! (`components/mqtt/entity.py` and `schemas.py`).

use crate::classes;
use crate::fields::{Fields, Problem, needed};
use crate::kinds::trigger;
use crate::kinds::{Around, Look, Thing, Told};
use crate::template::{Said, Template};
use crate::text;
use crate::weight::{Room, is_of_a_password};
use crate::wish::{AskError, Wish};
use cave_home_hub::{Attributes, DeviceInfo};
use cave_home_mqtt::broker::topic::topic_matches;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::ORDER_LIFETIME;
use serde_json::Value;
use std::time::{Duration, Instant};

/// The name of this device family in the home: that of the integration of
/// Home Assistant.
pub const PLATFORM: &str = "mqtt";

/// How many characters of a name, a model or a version are kept.
const LONGEST_NAME: usize = 64;

/// The most bytes of what a thing or a device is known by, and how many names
/// of that kind a device has.
const LONGEST_ID: usize = 255;
pub const MAX_NAMES: usize = 8;
/// The most topics that say whether a thing is there.
pub const MAX_PRESENCES: usize = 16;
/// The most attributes a device can give a thing by itself, and the most bytes
/// all of them can have.
const MAX_ATTRIBUTES: usize = 128;
const MAX_ATTRIBUTE_BYTES: usize = 16 * 1024;

/// Attributes that are the home's in every kind (`MQTT_ATTRIBUTES_BLOCKED`).
const HOME_ATTRIBUTES: [&str; 18] = [
    "assumed_state",
    "available",
    "device_class",
    "device_info",
    "entity_category",
    "entity_id",
    "entity_picture",
    "entity_registry_enabled_default",
    "extra_state_attributes",
    "force_update",
    "friendly_name",
    "group_entities",
    "icon",
    "should_poll",
    "state",
    "supported_features",
    "unique_id",
    "unit_of_measurement",
];

/// The words for the encoding in which a device speaks: UTF-8, as Python calls
/// it.
const ENCODINGS: [&str; 4] = ["utf-8", "utf8", "utf_8", "u8"];

/// The part of the home that speaks to locks of Nuki itself, and what it hears
/// and says below `nuki/` and the number of a lock (`home/broker.rs` of
/// cave-home-lock).
const LOCKS: &str = "nuki";
const OF_LOCKS: [&str; 16] = [
    "batteryChargeState",
    "batteryCharging",
    "batteryCritical",
    "commandResponse",
    "connected",
    "deviceType",
    "doorsensorBatteryCritical",
    "doorsensorState",
    "firmware",
    "keypadBatteryCritical",
    "lockAction",
    "lockActionEvent",
    "mode",
    "name",
    "ringactionTimestamp",
    "state",
];

/// Which of several topics counts for whether a thing is there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    All,
    Any,
    Latest,
}

/// A topic on which a device says whether it is there.
#[derive(Clone)]
struct Presence {
    topic: String,
    template: Option<Template>,
    yes: String,
    no: String,
    is_there: bool,
}

impl Presence {
    fn read(fields: Fields<'_>, topic: String, template: &'static str) -> Result<Self, Problem> {
        Ok(Self {
            topic,
            template: fields.template(template)?,
            yes: fields.text_or("payload_available", "online")?,
            no: fields.text_or("payload_not_available", "offline")?,
            is_there: false,
        })
    }
}

/// What a message on one of its topics is about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Presence(usize),
    Attributes,
    Part(u8),
}

/// How a thing is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    /// It cannot be reached.
    Away,
    /// Its state and its attributes.
    There(String, Attributes),
}

/// A message for a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub topic: String,
    pub payload: String,
    pub way: Way,
}

/// How a device is told what somebody wants of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Way {
    pub qos: QoS,
    pub retain: bool,
    /// How long a message counts. After that the broker does not hand it out any
    /// more. `None`: it does not say.
    pub counts_for: Option<Duration>,
    /// Whether the broker keeps nothing at the topic any more once the device has
    /// been told.
    pub clears: bool,
}

impl Way {
    /// The one of the announcement.
    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        Ok(Self {
            qos: match fields.count("qos", 0)? {
                None | Some(0) => QoS::AtMostOnce,
                Some(1) => QoS::AtLeastOnce,
                Some(2) => QoS::ExactlyOnce,
                Some(_) => return Err(Problem::Value("qos")),
            },
            retain: fields.is("retain", false)?,
            counts_for: expiry(fields)?,
            clears: false,
        })
    }

    /// The one for `wish` of `thing`, where the announcement says this one.
    ///
    /// What opens something is told for a moment, whatever is said about `qos` and
    /// `retain`: with either of them the broker keeps an order for a device that is
    /// away, and a door would open when nobody expects it any more. The same goes for
    /// a lawn mower that is to start. A device that
    /// knows better how long its orders count, one that sleeps for example, says it.
    fn of(self, thing: &Thing, wish: &Wish) -> Self {
        if self.counts_for.is_some() || !thing.is_for_now(wish) {
            return self;
        }
        Self {
            qos: QoS::AtMostOnce,
            retain: false,
            counts_for: Some(ORDER_LIFETIME),
            // That a valve is to close may be kept there, and is over with this.
            clears: self.retain,
        }
    }
}

/// An announced thing.
#[derive(Clone)]
pub struct Entity {
    thing: Thing,
    /// What it is called without its device.
    own_name: String,
    pub description: Description,
    presences: Vec<Presence>,
    mode: Mode,
    /// What the last message about it said.
    latest: bool,
    attributes_topic: Option<String>,
    attributes_template: Option<Template>,
    attributes: Attributes,
    icon: Option<String>,
    picture: Option<String>,
    way: Way,
}

/// What the home is told about a thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    pub domain: String,
    pub unique_id: Option<String>,
    /// With the name of its device in front.
    pub name: String,
    /// What its id in the home is made of, if it is not its name.
    pub object_id: Option<String>,
    pub device: Option<DeviceInfo>,
    /// The device that one is a part of, if it is.
    pub parent: Option<DeviceInfo>,
    /// The part of the home that has such devices already, by the topics on
    /// which this one speaks and listens.
    pub left_to: Option<&'static str>,
    /// Whether the household should see it without asking for it.
    pub is_wanted: bool,
}

impl Description {
    /// The device it introduced itself with, which can hold others.
    pub fn whole_device(&self) -> Option<&DeviceInfo> {
        self.parent.as_ref().or(self.device.as_ref())
    }

    /// Whether the device it belongs to is such a one, or the one that holds it.
    pub fn is_of(&self, is_such: impl Fn(&DeviceInfo) -> bool) -> bool {
        self.device.iter().chain(&self.parent).any(is_such)
    }
}

impl Entity {
    /// Read the announcement `fields` of a thing of the kind `component`.
    ///
    /// # Errors
    /// It cannot be shown as it is announced.
    pub fn read(component: &str, fields: Fields<'_>) -> Result<Self, Problem> {
        let thing = Thing::read(component, fields)?;
        let is_trigger = component == "device_automation";
        let (device, parent) = devices(fields, is_trigger)?;
        if let Some(origin) = fields.fields("origin")? {
            check_origin(origin)?;
        }
        let encoding = fields.text_or("encoding", "utf-8")?;
        if !ENCODINGS.contains(&&*encoding.to_lowercase()) {
            return Err(Problem::Value("encoding"));
        }
        let category = fields.one_of("entity_category", &["config", "diagnostic"])?;
        // What only says something sets nothing.
        if category == Some("config") && ["binary_sensor", "sensor"].contains(&component) {
            return Err(Problem::Value("entity_category"));
        }
        fields.is("visible_by_default", true)?;
        let way = Way::read(fields)?;
        let icon = fields.text("icon")?;
        if icon.as_ref().is_some_and(|icon| !icon.contains(':')) {
            return Err(Problem::Value("icon"));
        }
        let (own_name, unique_id) = if is_trigger {
            let (name, id) = trigger::names(fields)?;
            // Other devices have the same ones.
            let whose = device.as_ref().and_then(device_key).unwrap_or_default();
            let id = format!("{id} of {whose}");
            if id.len() > 2 * LONGEST_ID {
                return Err(Problem::Value("type"));
            }
            (Some(name), Some(id))
        } else {
            (own_name(component, fields)?, unique_id(fields)?)
        };
        let device_name = device.as_ref().and_then(|device| device.name.clone());
        let name = match (device_name, own_name.clone()) {
            (Some(device), Some(own)) => format!("{device} {own}"),
            (Some(device), None) => device,
            (None, own) => own.unwrap_or_default(),
        };
        let object_id = fields.text("default_entity_id")?;
        let (mode, presences) = presences(fields)?;
        Ok(Self {
            thing,
            own_name: own_name.unwrap_or_default(),
            description: Description {
                domain: if is_trigger { "event" } else { component }.to_owned(),
                unique_id,
                name: one_line(&name, 2 * LONGEST_NAME),
                object_id: object_id
                    .and_then(|id| Some(id.split_once('.')?.1.to_owned()))
                    .map(|id| one_line(&id, 2 * LONGEST_NAME))
                    .filter(|id| !id.is_empty()),
                device,
                parent,
                left_to: left_to(fields),
                is_wanted: fields.is("enabled_by_default", true)?,
            },
            presences,
            mode,
            latest: false,
            attributes_topic: fields.heard_on("json_attributes_topic")?,
            attributes_template: fields.template("json_attributes_template")?,
            attributes: Attributes::new(),
            icon: icon.map(|icon| one_line(&icon, LONGEST_NAME)),
            picture: page(fields, "entity_picture")?,
            way,
        })
    }

    /// The topics with what a message there is about, in the order in which
    /// they are heard.
    fn slots(&self) -> impl Iterator<Item = (&str, Slot)> {
        let presences = self.presences.iter().enumerate();
        self.attributes_topic
            .iter()
            .map(|topic| (&**topic, Slot::Attributes))
            .chain(presences.map(|(place, presence)| (&*presence.topic, Slot::Presence(place))))
            .chain(
                self.thing
                    .topics()
                    .into_iter()
                    .map(|(topic, part)| (topic, Slot::Part(part))),
            )
    }

    /// The topics it listens to, each once.
    pub fn topics(&self) -> Vec<String> {
        let mut topics: Vec<String> = self.slots().map(|(topic, _)| topic.to_owned()).collect();
        topics.sort_unstable();
        topics.dedup();
        topics
    }

    /// Take in what was said on `topic`. `filters` are those of its topics
    /// that it is to be heard on: all that match, or those that are new.
    pub fn hear(
        &mut self,
        topic: &str,
        said: &Said<'_>,
        entity_id: &str,
        now: (Instant, time::OffsetDateTime),
        is_new: impl Fn(&str) -> bool,
    ) {
        let slots: Vec<Slot> = self
            .slots()
            .filter(|(filter, _)| topic_matches(filter, topic) && is_new(filter))
            .map(|(_, slot)| slot)
            .collect();
        let name = self.own_name.clone();
        let around = Around {
            entity_id,
            name: &name,
            now: now.0,
            time: now.1,
        };
        for slot in slots {
            match slot {
                Slot::Presence(place) => self.hear_presence(place, said, &around),
                Slot::Attributes => self.hear_attributes(said, &around),
                // What nobody can use changes nothing.
                Slot::Part(part) => {
                    let _ = self.thing.hear(part, said, &around);
                }
            }
        }
    }

    fn hear_presence(&mut self, place: usize, said: &Said<'_>, around: &Around<'_>) {
        let Some(presence) = self.presences.get_mut(place) else {
            return;
        };
        let Some(text) = around.read(presence.template.as_ref(), said) else {
            return;
        };
        let is_there = if text == presence.yes {
            true
        } else if text == presence.no {
            false
        } else {
            return;
        };
        presence.is_there = is_there;
        self.latest = is_there;
    }

    fn hear_attributes(&mut self, said: &Said<'_>, around: &Around<'_>) {
        let read;
        let object = if self.attributes_template.is_none() {
            said.json()
        } else {
            let text = around.read(self.attributes_template.as_ref(), said);
            read = text.and_then(|text| serde_json::from_str(&text).ok());
            read.as_ref()
        };
        let Some(object) = object.and_then(Value::as_object) else {
            return;
        };
        let own = self.thing.own_attributes();
        let is_free = |name: &str| !HOME_ATTRIBUTES.contains(&name) && !own.contains(&name);
        let mut bytes = 0_usize;
        let mut room = Room::new();
        self.attributes = object
            .iter()
            .filter(|(name, value)| is_free(name) && !is_of_a_password(name, value))
            .take(MAX_ATTRIBUTES)
            .take_while(|(name, value)| {
                // Of something long this one looks only at the beginning.
                room.takes(name, value) && {
                    bytes = bytes.saturating_add(name.len() + size(value));
                    bytes <= MAX_ATTRIBUTE_BYTES
                }
            })
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
    }

    /// Whether the device says that it is there.
    fn is_there(&self) -> bool {
        let mut each = self.presences.iter().map(|presence| presence.is_there);
        let is_there = self.presences.is_empty()
            || match self.mode {
                Mode::All => each.all(|is_there| is_there),
                Mode::Any => each.any(|is_there| is_there),
                Mode::Latest => self.latest,
            };
        is_there && !self.thing.is_silent()
    }

    pub fn view(&self) -> View {
        if !self.is_there() {
            return View::Away;
        }
        let Look { state, attributes } = self.thing.look();
        let mut attributes: Attributes = attributes
            .into_iter()
            .chain(self.attributes.clone())
            .collect();
        for (name, value) in [("icon", &self.icon), ("entity_picture", &self.picture)] {
            if let Some(value) = value {
                // An update can have said another picture since.
                attributes
                    .entry(name.to_owned())
                    .or_insert_with(|| value.clone().into());
            }
        }
        View::There(state.unwrap_or_else(|| "unknown".to_owned()), attributes)
    }

    /// What to tell the device for `wish`, and how the thing is then. Nothing
    /// has changed until somebody puts that in its place.
    ///
    /// # Errors
    /// It cannot do that.
    pub fn ask(
        &self,
        wish: &Wish,
        entity_id: &str,
        now: (Instant, time::OffsetDateTime),
    ) -> Result<(Vec<Message>, Thing), AskError> {
        let around = Around {
            entity_id,
            name: &self.own_name,
            now: now.0,
            time: now.1,
        };
        let mut thing = self.thing.clone();
        let told = thing.ask(wish, &around)?;
        let way = self.way.of(&self.thing, wish);
        let message = |(topic, payload): Told| Message {
            topic,
            payload,
            way,
        };
        Ok((told.into_iter().map(message).collect(), thing))
    }

    /// Be as the home assumes after a wish.
    pub fn be(&mut self, thing: Thing) {
        self.thing = thing;
    }

    pub fn next_moment(&self) -> Option<Instant> {
        self.thing.next_moment()
    }

    pub fn pass(&mut self, now: Instant) {
        self.thing.pass(now);
    }

    /// Be as `before` was, which this one takes the place of.
    pub fn take_over(&mut self, before: &Self) {
        self.thing.take_over(&before.thing);
        self.latest = before.latest;
        for presence in &mut self.presences {
            let mut known = before.presences.iter();
            presence.is_there = known
                .find(|known| known.topic == presence.topic)
                .is_some_and(|known| known.is_there);
        }
        if self.attributes_topic.is_some() {
            self.attributes.clone_from(&before.attributes);
        }
    }
}

/// What a device is known by: its first identifier, or its first connection.
pub fn device_key(device: &DeviceInfo) -> Option<String> {
    let mut names = device.identifiers.iter().chain(&device.connections);
    names.next().map(|(kind, name)| format!("{kind} {name}"))
}

/// The part of the home for a device that says or hears on one of its topics
/// what that part does itself. It knows nothing else below that word, so the
/// rest is shown from here.
fn left_to(fields: Fields<'_>) -> Option<&'static str> {
    let is_topic = |name: &str| name.ends_with("topic") && !name.starts_with("availability");
    let is_number = |word: &str| {
        word.bytes().all(|sign| sign.is_ascii_hexdigit())
            && u32::from_str_radix(word, 16).is_ok_and(|number| number > 0)
    };
    let is_of_a_lock = |topic: &str| {
        let below = topic
            .strip_prefix(LOCKS)
            .and_then(|rest| rest.strip_prefix('/'));
        let words = below.and_then(|below| below.split_once('/'));
        words.is_some_and(|(number, what)| is_number(number) && OF_LOCKS.contains(&what))
    };
    let topics = fields.0.iter().filter(|(name, _)| is_topic(name));
    let mut topics = topics.filter_map(|(_, topic)| topic.as_str());
    topics.any(is_of_a_lock).then_some(LOCKS)
}

fn unique_id(fields: Fields<'_>) -> Result<Option<String>, Problem> {
    let id = fields.text("unique_id")?.filter(|id| !id.is_empty());
    if id.as_ref().is_some_and(|id| id.len() > LONGEST_ID) {
        return Err(Problem::Value("unique_id"));
    }
    Ok(id)
}

/// The bytes of `value`, roughly.
fn size(value: &Value) -> usize {
    match value {
        Value::String(text) => text.len(),
        Value::Array(list) => list.iter().map(size).sum::<usize>() + 2,
        Value::Object(map) => map
            .iter()
            .map(|(name, value)| name.len() + size(value))
            .sum::<usize>(),
        _ => 8,
    }
}

/// The name of a thing without its device, `None` if it has none by its own
/// wish (`_set_entity_name`).
fn own_name(domain: &str, fields: Fields<'_>) -> Result<Option<String>, Problem> {
    if fields.has("name") {
        return fields.text_or_null("name");
    }
    let class = fields.get("device_class").and_then(Value::as_str);
    let class = class.map(str::to_lowercase).filter(|class| {
        [
            "sensor",
            "binary_sensor",
            "button",
            "number",
            "event",
            "update",
        ]
        .contains(&domain)
            && class != "enum"
    });
    Ok(Some(class.map_or_else(
        || Thing::default_name(domain).to_owned(),
        |class| classes::title(&class),
    )))
}

/// The topics that say whether a thing is there, and how they count together.
fn presences(fields: Fields<'_>) -> Result<(Mode, Vec<Presence>), Problem> {
    if fields.has("availability") && fields.has("availability_topic") {
        return Err(Problem::NotTogether("availability", "availability_topic"));
    }
    let mode = match fields.text("availability_mode")?.as_deref() {
        Some("all") => Mode::All,
        Some("any") => Mode::Any,
        None | Some("latest") => Mode::Latest,
        Some(_) => return Err(Problem::Value("availability_mode")),
    };
    let mut presences: Vec<Presence> = Vec::new();
    if let Some(topic) = fields.heard_on("availability_topic")? {
        presences.push(Presence::read(fields, topic, "availability_template")?);
    }
    let entries = fields.list("availability").unwrap_or_default();
    if entries.len() > MAX_PRESENCES {
        return Err(Problem::Value("availability"));
    }
    for entry in entries {
        let entry = entry.as_object().map(Fields);
        let entry = entry.ok_or(Problem::Value("availability"))?;
        let known = [
            "topic",
            "payload_available",
            "payload_not_available",
            "value_template",
        ];
        if entry.0.keys().any(|name| !known.contains(&&**name)) {
            return Err(Problem::Value("availability"));
        }
        let topic = needed("topic", entry.heard_on("topic")?)?;
        let presence = Presence::read(entry, topic, "value_template")?;
        // One topic says one thing, the last one that was announced.
        presences.retain(|known| known.topic != presence.topic);
        presences.push(presence);
    }
    Ok((mode, presences))
}

/// Look at the program an announcement comes from. Nothing is done with it.
pub fn check_origin(origin: Fields<'_>) -> Result<(), Problem> {
    let known = ["name", "sw_version", "support_url"];
    let is_known = origin.0.keys().all(|name| known.contains(&&**name));
    if !is_known || origin.text("name").ok().flatten().is_none() {
        return Err(Problem::Value("origin"));
    }
    origin.text("sw_version")?;
    page(origin, "support_url")?;
    Ok(())
}

/// How long a message for the device counts: whole seconds, or days, hours,
/// minutes and seconds together, of which the whole seconds count
/// (`valid_message_expiry_interval`).
fn expiry(fields: Fields<'_>) -> Result<Option<Duration>, Problem> {
    let name = "message_expiry_interval";
    let seconds = match fields.get(name) {
        None => return Ok(None),
        Some(Value::Bool(is_one)) => Some(u64::from(*is_one)),
        Some(Value::Object(parts)) => {
            let parts = Fields(parts);
            let known = ["days", "hours", "minutes", "seconds", "milliseconds"];
            let mut seconds = 0.0;
            for (part, length) in known.into_iter().zip([86400.0, 3600.0, 60.0, 1.0, 0.001]) {
                let given = parts.number(part).map_err(|_| Problem::Value(name))?;
                seconds = given.unwrap_or(0.0).mul_add(length, seconds);
            }
            let is_known = parts.0.keys().all(|part| known.contains(&&**part));
            let time = Duration::try_from_secs_f64(seconds).ok();
            let time = time.filter(|_| !parts.0.is_empty() && is_known);
            time.map(|time| time.as_secs())
        }
        Some(value) => value.as_u64(),
    };
    let seconds = seconds.ok_or(Problem::Value(name))?;
    Ok(Some(Duration::from_secs(seconds)))
}

/// The device a thing belongs to, and the one that is a part of, if it is.
fn devices(
    fields: Fields<'_>,
    is_trigger: bool,
) -> Result<(Option<DeviceInfo>, Option<DeviceInfo>), Problem> {
    let Some(given) = fields.fields("device")? else {
        return Ok((None, None));
    };
    let Some(within) = given.fields("child_device")?.filter(|_| !is_trigger) else {
        return Ok((Some(device(given)?), None));
    };
    let mut outer = given.0.clone();
    outer.remove("child_device");
    let outer = device(Fields(&outer))?;
    if !fields.has("unique_id") {
        return Err(Problem::Missing("unique_id"));
    }
    if within
        .0
        .keys()
        .any(|name| !["identifiers", "name"].contains(&&**name))
    {
        return Err(Problem::Value("child_device"));
    }
    let inner = device(within)?;
    let is_outer = |name| outer.identifiers.contains(name);
    if inner.identifiers.iter().any(is_outer) {
        return Err(Problem::Value("child_device"));
    }
    let inner = DeviceInfo {
        via_device: outer.identifiers.first().cloned(),
        ..inner
    };
    Ok((Some(inner), Some(outer)))
}

/// What a device says about itself (`MQTT_DEVICE_INFO_SCHEMA`).
pub fn device(fields: Fields<'_>) -> Result<DeviceInfo, Problem> {
    let known = [
        "identifiers",
        "connections",
        "manufacturer",
        "model",
        "model_id",
        "name",
        "hw_version",
        "serial_number",
        "sw_version",
        "via_device",
        "suggested_area",
        "configuration_url",
        // An older word for `via_device`, which says nothing any more.
        "via_hub",
    ];
    if fields.0.keys().any(|name| !known.contains(&&**name)) {
        return Err(Problem::Value("device"));
    }
    let line = |name: &'static str| {
        let text = fields.text(name)?.map(|text| one_line(&text, LONGEST_NAME));
        Ok::<_, Problem>(text.filter(|text| !text.is_empty()))
    };
    let ours = |id: String| (PLATFORM.to_owned(), id);
    let identifiers = fields.texts("identifiers")?.unwrap_or_default();
    let mut connections = Vec::new();
    for entry in fields.list("connections").unwrap_or_default() {
        let pair = entry.as_array().filter(|pair| pair.len() == 2);
        let pair = pair.and_then(|pair| Some((text::json(&pair[0])?, text::json(&pair[1])?)));
        let (kind, value) = pair.ok_or(Problem::Value("connections"))?;
        let value = if kind == "mac" { mac(&value) } else { value };
        connections.push((kind, value));
    }
    // What says nothing tells no device from another.
    let is_something = |id: &String| !id.trim().is_empty() && id.len() <= LONGEST_ID;
    let identifiers: Vec<_> = identifiers
        .into_iter()
        .filter(is_something)
        .take(MAX_NAMES)
        .map(ours)
        .collect();
    connections.retain(|(kind, value)| is_something(value) && kind.len() <= LONGEST_ID);
    connections.truncate(MAX_NAMES);
    if identifiers.is_empty() && connections.is_empty() {
        return Err(Problem::NoIdentity);
    }
    page(fields, "configuration_url")?;
    // No device is reached through itself.
    let via = fields.text("via_device")?.map(ours);
    let via = via.filter(|via| !identifiers.contains(via));
    Ok(DeviceInfo {
        identifiers,
        connections,
        manufacturer: line("manufacturer")?,
        name: line("name")?,
        model: line("model")?,
        sw_version: line("sw_version")?,
        hw_version: line("hw_version")?,
        serial_number: line("serial_number")?,
        via_device: via,
        suggested_area: line("suggested_area")?,
        ..DeviceInfo::default()
    })
}

/// A hardware address in small letters with a colon behind every second one, if
/// it is written in one of the usual ways (`format_mac`,
/// `helpers/device_registry.py`).
fn mac(address: &str) -> String {
    let has = |sign: char, count: usize, length: usize| {
        address.len() == length && address.matches(sign).count() == count
    };
    if has(':', 5, 17) {
        return address.to_lowercase();
    }
    let digits = if has('-', 5, 17) {
        address.replace('-', "")
    } else if has('.', 2, 14) {
        address.replace('.', "")
    } else {
        address.to_owned()
    };
    if digits.len() != 12 || !digits.is_ascii() {
        return address.to_owned();
    }
    let digits = digits.to_lowercase();
    let pairs: Vec<&str> = (0..6).map(|pair| &digits[2 * pair..2 * pair + 2]).collect();
    pairs.join(":")
}

/// The address of a page or a picture.
pub fn page(fields: Fields<'_>, name: &'static str) -> Result<Option<String>, Problem> {
    let Some(address) = fields.text(name)? else {
        return Ok(None);
    };
    let is_page = ["http://", "https://"].iter().any(|scheme| {
        address
            .strip_prefix(scheme)
            .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
    }) || (name == "configuration_url" && address.starts_with("homeassistant://"));
    if !is_page || address.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Problem::Value(name));
    }
    Ok(Some(address))
}

/// `text` as one line of at most `longest` characters.
fn one_line(text: &str, longest: usize) -> String {
    let text = text.replace(char::is_control, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words.join(" ").chars().take(longest).collect();
    line.trim_end().to_owned()
}
