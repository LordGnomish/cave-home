// SPDX-License-Identifier: Apache-2.0
//! The things a device does, in the words of the home: their names, their
//! states and attributes, and what a wish of the home is for the device.
//!
//! All of it is as in Home Assistant 2026.5.2 (Apache-2.0,
//! `components/esphome` and the components of the domains), and as
//! `aioesphomeapi` 44.24.1 (MIT) writes the commands, unless something else
//! is said.

mod classes;
mod climate;
mod cover;
mod fan;
mod light;
mod lock;
mod naming;
mod numbers;
mod readings;
mod settings;

use super::line::Refusal;
use super::session::Version;
use super::wish::Wish;
use crate::messages::{ButtonCommandRequest, Listed, Numbered, State, SwitchCommandRequest};
use cave_home_hub::Attributes;
use chrono::{SecondsFormat, Utc};
use serde_json::{Value, json};

pub use naming::describe;

const UNKNOWN: &str = "unknown";

/// The kinds of things there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    BinarySensor,
    Button,
    Climate,
    Cover,
    Fan,
    Light,
    Lock,
    Number,
    Select,
    Sensor,
    Switch,
    TextSensor,
}

impl Kind {
    /// The kind in a unique id (`_TYPE_TO_NAME` in `model.py`).
    const fn name(self) -> &'static str {
        match self {
            Self::BinarySensor => "binary_sensor",
            Self::Button => "button",
            Self::Climate => "climate",
            Self::Cover => "cover",
            Self::Fan => "fan",
            Self::Light => "light",
            Self::Lock => "lock",
            Self::Number => "number",
            Self::Select => "select",
            Self::Sensor => "sensor",
            Self::Switch => "switch",
            Self::TextSensor => "text_sensor",
        }
    }

    /// The domain in the home.
    const fn domain(self) -> &'static str {
        match self {
            // It tells something, like the others.
            Self::TextSensor => Self::Sensor.name(),
            kind => kind.name(),
        }
    }

    const fn of(listed: &Listed) -> Self {
        match listed {
            Listed::BinarySensor(_) => Self::BinarySensor,
            Listed::Button(_) => Self::Button,
            Listed::Climate(_) => Self::Climate,
            Listed::Cover(_) => Self::Cover,
            Listed::Fan(_) => Self::Fan,
            Listed::Light(_) => Self::Light,
            Listed::Lock(_) => Self::Lock,
            Listed::Number(_) => Self::Number,
            Listed::Select(_) => Self::Select,
            Listed::Sensor(_) => Self::Sensor,
            Listed::Switch(_) => Self::Switch,
            Listed::TextSensor(_) => Self::TextSensor,
        }
    }
}

/// What a device calls one of its things in its messages: the kind, the device
/// behind it (0 for itself) and the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThingKey(Kind, u32, u32);

impl ThingKey {
    /// The thing that `state` is about.
    pub const fn of(state: &State) -> Self {
        match state {
            State::BinarySensor(is) => Self(Kind::BinarySensor, is.device_id, is.key),
            State::Climate(is) => Self(Kind::Climate, is.device_id, is.key),
            State::Cover(is) => Self(Kind::Cover, is.device_id, is.key),
            State::Fan(is) => Self(Kind::Fan, is.device_id, is.key),
            State::Light(is) => Self(Kind::Light, is.device_id, is.key),
            State::Lock(is) => Self(Kind::Lock, is.device_id, is.key),
            State::Number(is) => Self(Kind::Number, is.device_id, is.key),
            State::Select(is) => Self(Kind::Select, is.device_id, is.key),
            State::Sensor(is) => Self(Kind::Sensor, is.device_id, is.key),
            State::Switch(is) => Self(Kind::Switch, is.device_id, is.key),
            State::TextSensor(is) => Self(Kind::TextSensor, is.device_id, is.key),
        }
    }
}

/// Something a device does or tells.
#[derive(Debug, Clone, PartialEq)]
pub struct Thing {
    listed: Listed,
    version: Version,
    /// How it is, `None` until the device has said it.
    pub state: Option<State>,
    /// When a button was pressed last, as far as this run of the hub knows.
    pressed: Option<String>,
    /// Whether a cover has been closing last, rather than opening.
    was_closing: bool,
}

/// The message with this number and this body.
type Message = (u32, Vec<u8>);

impl Thing {
    pub const fn new(listed: Listed, version: Version) -> Self {
        Self {
            listed,
            version,
            state: None,
            pressed: None,
            was_closing: false,
        }
    }

    pub const fn key(&self) -> ThingKey {
        let listed = &self.listed;
        ThingKey(Kind::of(listed), listed.device_id(), listed.key())
    }

    /// Whether the services of the hub itself ask it for something.
    pub const fn is_switched_by_the_home(&self) -> bool {
        matches!(self.listed, Listed::Light(_) | Listed::Switch(_))
    }

    /// This was `before` until the device introduced itself once more. What it
    /// said then still holds if it was only asleep: `before` has no state
    /// otherwise.
    pub fn goes_on_from(&mut self, before: Self) {
        self.pressed = before.pressed;
        self.was_closing = before.was_closing;
        if before.listed == self.listed {
            self.state = before.state;
        }
    }

    /// The device has said how it is.
    pub fn hears(&mut self, state: State) {
        if let State::Cover(cover) = &state {
            match cover.current_operation {
                cover::IS_OPENING => self.was_closing = false,
                cover::IS_CLOSING => self.was_closing = true,
                _ => {}
            }
        }
        self.state = Some(state);
    }

    /// A button has been pressed.
    pub fn is_pressed(&mut self) {
        self.pressed = Some(Utc::now().to_rfc3339_opts(SecondsFormat::Micros, false));
    }

    /// The state and the attributes for the home, for a device that is there.
    pub fn shown(&self) -> (String, Attributes) {
        let mut attributes = Attributes::new();
        let state = match (&self.listed, &self.state) {
            (Listed::BinarySensor(listed), _) if listed.is_status_binary_sensor => {
                Some(on_off(true))
            }
            (Listed::BinarySensor(_), Some(State::BinarySensor(is))) if !is.missing_state => {
                Some(on_off(is.state))
            }
            (Listed::Switch(listed), state) => {
                assumed(&mut attributes, listed.assumed_state);
                match state {
                    Some(State::Switch(is)) => Some(on_off(is.state)),
                    _ => None,
                }
            }
            (Listed::Button(_), _) => self.pressed.clone(),
            (Listed::Sensor(listed), state) => {
                readings::sensor(listed, only!(state, Sensor), &mut attributes)
            }
            (Listed::TextSensor(listed), state) => readings::text(listed, only!(state, TextSensor)),
            (Listed::Light(listed), state) => {
                light::shown(listed, only!(state, Light), &mut attributes)
            }
            (Listed::Cover(listed), state) => {
                cover::shown(listed, self.version, only!(state, Cover), &mut attributes)
            }
            (Listed::Lock(listed), state) => {
                lock::shown(listed, only!(state, Lock), &mut attributes)
            }
            (Listed::Climate(listed), state) => {
                climate::shown(listed, self.version, only!(state, Climate), &mut attributes)
            }
            (Listed::Fan(listed), state) => fan::shown(listed, only!(state, Fan), &mut attributes),
            (Listed::Number(listed), state) => {
                settings::number(listed, only!(state, Number), &mut attributes)
            }
            (Listed::Select(listed), state) => {
                settings::select(listed, only!(state, Select), &mut attributes)
            }
            (Listed::BinarySensor(_), _) => None,
        };
        self.add_common(&mut attributes);
        (state.unwrap_or_else(|| UNKNOWN.to_owned()), attributes)
    }

    /// The same for a device that is not there. Only a thing that says whether
    /// its device is there has a state then.
    pub fn shown_without_the_device(&self) -> Option<(String, Attributes)> {
        match &self.listed {
            Listed::BinarySensor(listed) if listed.is_status_binary_sensor => {
                let mut attributes = Attributes::new();
                self.add_common(&mut attributes);
                Some((on_off(false), attributes))
            }
            _ => None,
        }
    }

    /// What things of several kinds have: a class, a unit, a picture.
    fn add_common(&self, attributes: &mut Attributes) {
        let (class, unit) = match &self.listed {
            Listed::BinarySensor(listed) => (&*listed.device_class, ""),
            Listed::Button(listed) => (&*listed.device_class, ""),
            Listed::Cover(listed) => (&*listed.device_class, ""),
            Listed::Number(listed) => (&*listed.device_class, &*listed.unit_of_measurement),
            Listed::Sensor(listed) => (&*listed.device_class, &*listed.unit_of_measurement),
            Listed::Switch(listed) => (&*listed.device_class, ""),
            Listed::TextSensor(listed) => (&*listed.device_class, ""),
            Listed::Climate(_)
            | Listed::Fan(_)
            | Listed::Light(_)
            | Listed::Lock(_)
            | Listed::Select(_) => ("", ""),
        };
        let class = classes::known(Kind::of(&self.listed).domain(), class);
        for (name, value) in [
            ("device_class", class),
            ("unit_of_measurement", Some(unit)),
            ("icon", Some(self.listed.icon())),
        ] {
            if let Some(value) = value.filter(|value| !value.is_empty()) {
                set(attributes, name, json!(value));
            }
        }
    }

    /// The message for the device when the home wants `wish`.
    pub fn message(&self, wish: &Wish) -> Result<Message, Refusal> {
        let state = &self.state;
        match (&self.listed, wish) {
            (Listed::Switch(listed), wish) => {
                let is_on = matches!(state, Some(State::Switch(is)) if is.state);
                let command = SwitchCommandRequest {
                    key: listed.key,
                    state: match wish {
                        Wish::TurnOn { .. } => true,
                        Wish::TurnOff => false,
                        Wish::Toggle => !is_on,
                        _ => return Err(Refusal::NotSupported),
                    },
                    device_id: listed.device_id,
                };
                Ok(command.body())
            }
            (Listed::Light(listed), wish) => light::message(listed, only!(state, Light), wish),
            (Listed::Cover(listed), Wish::Cover(wish)) => cover::message(
                listed,
                self.version,
                only!(state, Cover),
                self.was_closing,
                *wish,
            ),
            (Listed::Lock(listed), Wish::Lock(wish, code)) => {
                lock::message(listed, *wish, code.as_deref())
            }
            (Listed::Climate(listed), wish) => {
                climate::message(listed, self.version, only!(state, Climate), wish)
            }
            (Listed::Fan(listed), wish) => fan::message(listed, only!(state, Fan), wish),
            (Listed::Button(listed), Wish::Press) => {
                let command = ButtonCommandRequest {
                    key: listed.key,
                    device_id: listed.device_id,
                };
                Ok(command.body())
            }
            (Listed::Number(listed), Wish::SetValue(value)) => settings::set_number(listed, *value),
            (Listed::Select(listed), Wish::Select(wish)) => {
                settings::choose(listed, only!(state, Select), wish)
            }
            _ => Err(Refusal::NotSupported),
        }
    }
}

/// The state of the kind `$kind` in `$state`, if it is one.
macro_rules! only {
    ($state:expr, $kind:ident) => {
        match $state {
            Some(State::$kind(is)) => Some(is),
            _ => None,
        }
    };
}
use only;

fn on_off(is_on: bool) -> String {
    if is_on { "on" } else { "off" }.to_owned()
}

fn set(attributes: &mut Attributes, name: &str, value: Value) {
    attributes.insert(name.to_owned(), value);
}

/// The device does not know for sure how the thing is.
fn assumed(attributes: &mut Attributes, is_assumed: bool) {
    if is_assumed {
        set(attributes, "assumed_state", json!(true));
    }
}
