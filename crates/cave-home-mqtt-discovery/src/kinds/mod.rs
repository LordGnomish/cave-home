// SPDX-License-Identifier: Apache-2.0
//! The kinds of things a device can announce, one module for each.
//!
//! A kind knows which topics it listens to, what the messages there mean, how
//! it looks in the home and what to tell the device. It knows nothing of the
//! broker or the home, and it hears the time instead of asking for it.

pub mod alarm;
pub mod binary_sensor;
pub mod button;
pub mod climate;
pub mod cover;
pub mod event;
pub mod fan;
pub mod humidifier;
pub mod lawn_mower;
pub mod light;
pub mod lock;
pub mod number;
mod part;
pub mod scene;
pub mod select;
pub mod sensor;
pub mod siren;
pub mod switch;
pub mod text;
pub mod trigger;
pub mod update;
pub mod vacuum;
pub mod valve;
pub mod water_heater;
pub mod when;

use crate::fields::{Fields, Problem};
use crate::template::{NoResult, Said, Template, Variables};
use crate::wish::{AskError, Wish};
use cave_home_hub::Attributes;
use cave_home_hub::command::{LawnMower as MowerWish, Valve as ValveWish};
use minijinja::Value;
use regex::{Regex, RegexBuilder};
use serde_json::Value as Json;
use std::time::Instant;
use time::{Date, OffsetDateTime, Time};

/// The most bytes of a word that a device says of itself. No state is longer.
pub const LONGEST: usize = 255;

/// The word a device says for a state it does not know.
pub const NOTHING: &str = "None";

/// What a kind is told besides a message or a wish.
#[derive(Clone, Copy)]
pub struct Around<'a> {
    pub entity_id: &'a str,
    /// What the thing is called, without its device.
    pub name: &'a str,
    pub now: Instant,
    pub time: OffsetDateTime,
}

impl Around<'_> {
    /// The names every template of a thing can use.
    fn variables(&self) -> Variables {
        Variables::from([
            ("entity_id", Value::from(self.entity_id)),
            ("name", Value::from(self.name)),
        ])
    }

    /// What has been said, read with `template`. Where the template misses
    /// something, it is the message itself.
    pub fn read(&self, template: Option<&Template>, said: &Said<'_>) -> Option<String> {
        read(template, said, self.variables())
    }
}

/// How a thing looks in the home.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Look {
    /// `None` if it is not known.
    pub state: Option<String>,
    pub attributes: Attributes,
}

impl Look {
    fn new(state: Option<impl Into<String>>) -> Self {
        Self {
            state: state.map(Into::into),
            attributes: Attributes::new(),
        }
    }

    fn with(mut self, name: &str, value: impl Into<Json>) -> Self {
        self.attributes.insert(name.to_owned(), value.into());
        self
    }

    /// The attribute `name` if there is a value for it.
    fn with_some(self, name: &str, value: Option<impl Into<Json>>) -> Self {
        match value {
            Some(value) => self.with(name, value),
            None => self,
        }
    }

    /// Say that the home only assumes how the thing is.
    fn assumed(self, is_assumed: bool) -> Self {
        self.with_some("assumed_state", is_assumed.then_some(true))
    }
}

/// A message for a device: its topic and its payload.
pub type Told = (String, String);

/// What all kinds have in common.
pub trait Kind: Sized + Clone + Send + 'static {
    /// The attributes that a device cannot set by itself.
    const OWN_ATTRIBUTES: &'static [&'static str] = &[];

    /// Read the fields of an announcement.
    ///
    /// # Errors
    /// The thing cannot be shown as it is announced.
    fn read(fields: Fields<'_>) -> Result<Self, Problem>;

    /// The topics it listens to, each with the number of the part it is about.
    fn topics(&self) -> Vec<(&str, u8)> {
        Vec::new()
    }

    /// Take in what has been said about `part`. `None` if there is nothing in
    /// it that can be used; the thing is as it was then.
    fn hear(&mut self, _part: u8, _said: &Said<'_>, _around: &Around<'_>) -> Option<()> {
        None
    }

    fn look(&self) -> Look;

    /// What to tell the device for `wish`. The thing is then as the home
    /// assumes, where the device does not say how it is.
    ///
    /// # Errors
    /// It cannot do that.
    fn ask(&mut self, _wish: &Wish, _around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        Err(AskError::NotSupported)
    }

    /// When something happens to it by itself.
    fn next_moment(&self) -> Option<Instant> {
        None
    }

    /// Have happen what is due.
    fn pass(&mut self, _now: Instant) {}

    /// Whether it has said nothing for longer than it should.
    fn is_silent(&self) -> bool {
        false
    }

    /// Be as `before` was. The announcement of the thing has changed, and it
    /// has not.
    fn take_over(&mut self, _before: &Self) {}
}

fn heard(template: Option<&Template>, said: &Said<'_>, around: &Around<'_>) -> Option<String> {
    around.read(template, said)
}

fn read(template: Option<&Template>, said: &Said<'_>, variables: Variables) -> Option<String> {
    let Some(template) = template else {
        return Some(said.text.to_string());
    };
    match template.read(said, variables) {
        Ok(text) => Some(text),
        Err(NoResult::Missing) => Some(said.text.to_string()),
        Err(NoResult::Failed) => None,
    }
}

/// The same for a message that is not used where the template misses
/// something.
fn heard_if_there(
    template: Option<&Template>,
    said: &Said<'_>,
    around: &Around<'_>,
) -> Option<String> {
    template.map_or_else(
        || Some(said.text.to_string()),
        |template| template.read(said, around.variables()).ok(),
    )
}

/// `value` in the words of the device.
fn worded(
    template: Option<&Template>,
    value: impl Into<Value>,
    around: &Around<'_>,
    own: impl IntoIterator<Item = (&'static str, Value)>,
) -> Result<String, AskError> {
    let value = value.into();
    let Some(template) = template else {
        return Ok(crate::text::value(&value));
    };
    let mut variables = around.variables();
    variables.extend(own);
    template
        .write(value, variables)
        .map_err(|_| AskError::Template)
}

/// Whether the device never says how it is, or wants the home not to wait for
/// it.
fn is_assumed(fields: Fields<'_>, state_topic: Option<&String>) -> Result<bool, Problem> {
    Ok(fields.is("optimistic", false)? || state_topic.is_none())
}

/// The most bytes the search for something takes, whatever a device wants it to
/// look like.
const MAX_PATTERN: usize = 64 * 1024;

/// The most bytes of the words for it. Reading them takes the longer the more
/// there are.
const LONGEST_FORM: usize = 1024;

/// How something has to look, in the words of the device. The search for it is
/// made ready each time it is used: it takes much more than the words, and is
/// seldom needed.
#[derive(Clone)]
struct Form(String);

impl Form {
    /// The form in the field `name`, if there is one.
    fn read(fields: Fields<'_>, name: &'static str) -> Result<Option<Self>, Problem> {
        let Some(given) = fields.get(name) else {
            return Ok(None);
        };
        let form = given.as_str().filter(|form| form.len() <= LONGEST_FORM);
        let form = form.map(|form| Self(form.to_owned()));
        let form = form.filter(|form| form.search().is_some());
        form.map(Some).ok_or(Problem::Value(name))
    }

    /// Whether `text` looks like it from its beginning, as Python's `match` has
    /// it.
    fn fits(&self, text: &str) -> bool {
        self.search().is_some_and(|search| search.is_match(text))
    }

    /// `None` if nobody can read it.
    fn search(&self) -> Option<Regex> {
        RegexBuilder::new(&format!("^(?:{})", self.0))
            .size_limit(MAX_PATTERN)
            .build()
            .ok()
    }
}

/// The names in the field `names`, which go with the topic `topic` and not one
/// without the other. The word for none of them, given with its field, is not
/// among them.
fn named_with(
    fields: Fields<'_>,
    names: &'static str,
    topic: &'static str,
    (field, nothing): (&'static str, &String),
) -> Result<Vec<String>, Problem> {
    if fields.has(names) != fields.has(topic) {
        return Err(Problem::NotTogether(topic, names));
    }
    let given = fields.texts(names)?.unwrap_or_default();
    if given.contains(nothing) {
        return Err(Problem::NotTogether(names, field));
    }
    Ok(given)
}

/// A thing of one of the kinds.
#[derive(Clone)]
pub enum Thing {
    Switch(switch::Switch),
    Light(light::Light),
    BinarySensor(binary_sensor::BinarySensor),
    Sensor(sensor::Sensor),
    Cover(Box<cover::Cover>),
    Lock(lock::Lock),
    Climate(Box<climate::Climate>),
    Button(button::Button),
    Number(number::Number),
    Select(select::Select),
    Event(event::Event),
    Trigger(trigger::Trigger),
    Fan(Box<fan::Fan>),
    Valve(valve::Valve),
    Siren(Box<siren::Siren>),
    Vacuum(vacuum::Vacuum),
    Humidifier(Box<humidifier::Humidifier>),
    WaterHeater(Box<water_heater::WaterHeater>),
    Alarm(alarm::Alarm),
    Text(text::Text),
    Update(update::Update),
    Scene(scene::Scene),
    LawnMower(lawn_mower::LawnMower),
    Date(Box<when::When<Date>>),
    Time(Box<when::When<Time>>),
    DateTime(Box<when::When<OffsetDateTime>>),
}

/// The same for every kind.
macro_rules! each {
    ($thing:expr, $kind:ident => $what:expr) => {
        match $thing {
            Self::Switch($kind) => $what,
            Self::Light($kind) => $what,
            Self::BinarySensor($kind) => $what,
            Self::Sensor($kind) => $what,
            Self::Cover($kind) => $what,
            Self::Lock($kind) => $what,
            Self::Climate($kind) => $what,
            Self::Button($kind) => $what,
            Self::Number($kind) => $what,
            Self::Select($kind) => $what,
            Self::Event($kind) => $what,
            Self::Trigger($kind) => $what,
            Self::Fan($kind) => $what,
            Self::Valve($kind) => $what,
            Self::Siren($kind) => $what,
            Self::Vacuum($kind) => $what,
            Self::Humidifier($kind) => $what,
            Self::WaterHeater($kind) => $what,
            Self::Alarm($kind) => $what,
            Self::Text($kind) => $what,
            Self::Update($kind) => $what,
            Self::Scene($kind) => $what,
            Self::LawnMower($kind) => $what,
            Self::Date($kind) => $what,
            Self::Time($kind) => $what,
            Self::DateTime($kind) => $what,
        }
    };
}

impl Thing {
    pub fn read(domain: &str, fields: Fields<'_>) -> Result<Self, Problem> {
        Ok(match domain {
            "switch" => Self::Switch(Kind::read(fields)?),
            "light" => Self::Light(Kind::read(fields)?),
            "binary_sensor" => Self::BinarySensor(Kind::read(fields)?),
            "sensor" => Self::Sensor(Kind::read(fields)?),
            "cover" => Self::Cover(Box::new(Kind::read(fields)?)),
            "lock" => Self::Lock(Kind::read(fields)?),
            "climate" => Self::Climate(Box::new(Kind::read(fields)?)),
            "button" => Self::Button(Kind::read(fields)?),
            "number" => Self::Number(Kind::read(fields)?),
            "select" => Self::Select(Kind::read(fields)?),
            "event" => Self::Event(Kind::read(fields)?),
            "device_automation" => Self::Trigger(Kind::read(fields)?),
            "fan" => Self::Fan(Box::new(Kind::read(fields)?)),
            "valve" => Self::Valve(Kind::read(fields)?),
            "siren" => Self::Siren(Box::new(Kind::read(fields)?)),
            "vacuum" => Self::Vacuum(Kind::read(fields)?),
            "humidifier" => Self::Humidifier(Box::new(Kind::read(fields)?)),
            "water_heater" => Self::WaterHeater(Box::new(Kind::read(fields)?)),
            "alarm_control_panel" => Self::Alarm(Kind::read(fields)?),
            "text" => Self::Text(Kind::read(fields)?),
            "update" => Self::Update(Kind::read(fields)?),
            "scene" => Self::Scene(Kind::read(fields)?),
            "lawn_mower" => Self::LawnMower(Kind::read(fields)?),
            "date" => Self::Date(Box::new(Kind::read(fields)?)),
            "time" => Self::Time(Box::new(Kind::read(fields)?)),
            "datetime" => Self::DateTime(Box::new(Kind::read(fields)?)),
            _ => return Err(Problem::Kind),
        })
    }

    /// What Home Assistant calls a thing of the kind `domain` that has no name
    /// and no class.
    pub fn default_name(domain: &str) -> &'static str {
        match domain {
            "switch" => "MQTT Switch",
            "light" => "MQTT LightEntity",
            "binary_sensor" => "MQTT Binary sensor",
            "sensor" => "MQTT Sensor",
            "cover" => "MQTT Cover",
            "lock" => "MQTT Lock",
            "climate" => "MQTT HVAC",
            "button" => "MQTT Button",
            "number" => "MQTT Number",
            "select" => "MQTT Select",
            "fan" => "MQTT Fan",
            "valve" => "MQTT Valve",
            "siren" => "MQTT Siren",
            "vacuum" => "MQTT State Vacuum",
            "humidifier" => "MQTT Humidifier",
            "water_heater" => "MQTT Water Heater",
            "alarm_control_panel" => "MQTT Alarm",
            "text" => "MQTT Text",
            "update" => "MQTT Update",
            "scene" => "MQTT Scene",
            "lawn_mower" => "MQTT Lawn Mower",
            "date" => "MQTT Date",
            "time" => "MQTT Time",
            "datetime" => "MQTT Date/Time",
            _ => "MQTT Event",
        }
    }

    /// Whether the order for `wish` must not come later than somebody expects it: it
    /// is for something that opens, or that has blades. An alarm that is switched off opens the house.
    /// That a valve is to close is no such order: water that runs on does more harm
    /// than a valve that closes late.
    pub fn is_for_now(&self, wish: &Wish) -> bool {
        match (self, wish) {
            (Self::Valve(_), Wish::Valve(ValveWish::Close)) => false,
            (Self::Valve(_), Wish::Valve(ValveWish::Position(to))) => to.get() > 0,
            (Self::Lock(_) | Self::Valve(_) | Self::Alarm(_), _)
            | (Self::LawnMower(_), Wish::LawnMower(MowerWish::Start)) => true,
            (Self::Cover(cover), _) => !cover.is_a_blind(),
            _ => false,
        }
    }

    pub const fn own_attributes(&self) -> &'static [&'static str] {
        match self {
            Self::Light(_) => light::Light::OWN_ATTRIBUTES,
            Self::Sensor(_) => sensor::Sensor::OWN_ATTRIBUTES,
            Self::Cover(_) => cover::Cover::OWN_ATTRIBUTES,
            Self::Lock(_) => lock::Lock::OWN_ATTRIBUTES,
            Self::Climate(_) => climate::Climate::OWN_ATTRIBUTES,
            Self::Number(_) => number::Number::OWN_ATTRIBUTES,
            Self::Select(_) => select::Select::OWN_ATTRIBUTES,
            Self::Event(_) => event::Event::OWN_ATTRIBUTES,
            Self::Trigger(_) => trigger::Trigger::OWN_ATTRIBUTES,
            Self::Fan(_) => fan::Fan::OWN_ATTRIBUTES,
            Self::Valve(_) => valve::Valve::OWN_ATTRIBUTES,
            Self::Siren(_) => siren::Siren::OWN_ATTRIBUTES,
            Self::Vacuum(_) => vacuum::Vacuum::OWN_ATTRIBUTES,
            Self::Humidifier(_) => humidifier::Humidifier::OWN_ATTRIBUTES,
            Self::WaterHeater(_) => water_heater::WaterHeater::OWN_ATTRIBUTES,
            Self::Alarm(_) => alarm::Alarm::OWN_ATTRIBUTES,
            Self::Text(_) => text::Text::OWN_ATTRIBUTES,
            Self::Switch(_)
            | Self::BinarySensor(_)
            | Self::Button(_)
            | Self::Update(_)
            | Self::Scene(_)
            | Self::LawnMower(_)
            | Self::Date(_)
            | Self::Time(_)
            | Self::DateTime(_) => &[],
        }
    }

    pub fn topics(&self) -> Vec<(&str, u8)> {
        each!(self, kind => kind.topics())
    }

    pub fn hear(&mut self, part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        each!(self, kind => kind.hear(part, said, around))
    }

    pub fn look(&self) -> Look {
        each!(self, kind => kind.look())
    }

    pub fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        each!(self, kind => kind.ask(wish, around))
    }

    pub fn next_moment(&self) -> Option<Instant> {
        each!(self, kind => kind.next_moment())
    }

    pub fn pass(&mut self, now: Instant) {
        each!(self, kind => kind.pass(now));
    }

    pub fn is_silent(&self) -> bool {
        each!(self, kind => kind.is_silent())
    }

    pub fn take_over(&mut self, before: &Self) {
        match (self, before) {
            (Self::Switch(now), Self::Switch(before)) => now.take_over(before),
            (Self::Light(now), Self::Light(before)) => now.take_over(before),
            (Self::BinarySensor(now), Self::BinarySensor(before)) => now.take_over(before),
            (Self::Sensor(now), Self::Sensor(before)) => now.take_over(before),
            (Self::Cover(now), Self::Cover(before)) => now.take_over(before),
            (Self::Lock(now), Self::Lock(before)) => now.take_over(before),
            (Self::Climate(now), Self::Climate(before)) => now.take_over(before),
            (Self::Number(now), Self::Number(before)) => now.take_over(before),
            (Self::Select(now), Self::Select(before)) => now.take_over(before),
            (Self::Event(now), Self::Event(before)) => now.take_over(before),
            (Self::Trigger(now), Self::Trigger(before)) => now.take_over(before),
            (Self::Fan(now), Self::Fan(before)) => now.take_over(before),
            (Self::Valve(now), Self::Valve(before)) => now.take_over(before),
            (Self::Siren(now), Self::Siren(before)) => now.take_over(before),
            (Self::Vacuum(now), Self::Vacuum(before)) => now.take_over(before),
            (Self::Humidifier(now), Self::Humidifier(before)) => now.take_over(before),
            (Self::WaterHeater(now), Self::WaterHeater(before)) => now.take_over(before),
            (Self::Alarm(now), Self::Alarm(before)) => now.take_over(before),
            (Self::Text(now), Self::Text(before)) => now.take_over(before),
            (Self::Update(now), Self::Update(before)) => now.take_over(before),
            (Self::LawnMower(now), Self::LawnMower(before)) => now.take_over(before),
            (Self::Date(now), Self::Date(before)) => now.take_over(before),
            (Self::Time(now), Self::Time(before)) => now.take_over(before),
            (Self::DateTime(now), Self::DateTime(before)) => now.take_over(before),
            // A button and a scene have nothing to remember, and the kind of a thing is a
            // part of its topic.
            _ => {}
        }
    }
}
