// SPDX-License-Identifier: Apache-2.0
//! The things a device does, in the words of the home: their names, their
//! states and attributes, and what a command of the home is for the device.
//!
//! All of it is as in Home Assistant (Apache-2.0,
//! `components/esphome` and the components of the domains), and as
//! `aioesphomeapi` (MIT) writes the commands, unless something else
//! is said.

mod classes;
mod climate;
mod commands;
mod cover;
mod degrees;
mod fan;
mod light;
mod lock;
mod naming;
mod numbers;
mod readings;
mod settings;
mod shown;

use super::session::Version;
use crate::messages::{
    ButtonCommandRequest, ClimateStateResponse, Listed, Numbered, State, SwitchCommandRequest,
    SwitchStateResponse, WaterHeaterStateResponse,
};
use cave_home_hub::{Attributes, Command, ControlError};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use serde_json::{Value, json};

pub use naming::{Identity, describe, is_called, unique_id_apart};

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
    AlarmControlPanel,
    Date,
    DateTime,
    Event,
    MediaPlayer,
    Text,
    Time,
    Update,
    Valve,
    WaterHeater,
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
            Self::AlarmControlPanel => "alarm_control_panel",
            Self::Date => "date",
            Self::DateTime => "datetime",
            Self::Event => "event",
            Self::MediaPlayer => "media_player",
            Self::Text => "text_info",
            Self::Time => "time",
            Self::Update => "update",
            Self::Valve => "valve",
            Self::WaterHeater => "water_heater",
        }
    }

    /// The domain in the home.
    const fn domain(self) -> &'static str {
        match self {
            // It tells something, like the others.
            Self::TextSensor => Self::Sensor.name(),
            Self::Text => "text",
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
            Listed::AlarmControlPanel(_) => Self::AlarmControlPanel,
            Listed::Date(_) => Self::Date,
            Listed::DateTime(_) => Self::DateTime,
            Listed::Event(_) => Self::Event,
            Listed::MediaPlayer(_) => Self::MediaPlayer,
            Listed::Text(_) => Self::Text,
            Listed::Time(_) => Self::Time,
            Listed::Update(_) => Self::Update,
            Listed::Valve(_) => Self::Valve,
            Listed::WaterHeater(_) => Self::WaterHeater,
        }
    }
}

/// What a device calls one of its things in its messages: the kind, the device
/// behind it (0 for itself) and the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThingKey(Kind, u32, u32);

impl ThingKey {
    /// Whether it is something that happens, and not how something is.
    pub const fn is_event(self) -> bool {
        matches!(self.0, Kind::Event)
    }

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
            State::AlarmControlPanel(is) => Self(Kind::AlarmControlPanel, is.device_id, is.key),
            State::Date(is) => Self(Kind::Date, is.device_id, is.key),
            State::DateTime(is) => Self(Kind::DateTime, is.device_id, is.key),
            State::Event(is) => Self(Kind::Event, is.device_id, is.key),
            State::MediaPlayer(is) => Self(Kind::MediaPlayer, is.device_id, is.key),
            State::Text(is) => Self(Kind::Text, is.device_id, is.key),
            State::Time(is) => Self(Kind::Time, is.device_id, is.key),
            State::Update(is) => Self(Kind::Update, is.device_id, is.key),
            State::Valve(is) => Self(Kind::Valve, is.device_id, is.key),
            State::WaterHeater(is) => Self(Kind::WaterHeater, is.device_id, is.key),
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
    /// The same for something that happens, and what it was.
    happened: Option<(DateTime<Utc>, String)>,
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
            happened: None,
        }
    }

    pub const fn key(&self) -> ThingKey {
        let listed = &self.listed;
        ThingKey(Kind::of(listed), listed.device_id(), listed.key())
    }

    /// Whether the home can ask it for something.
    pub const fn can_be_asked(&self) -> bool {
        !matches!(
            self.listed,
            Listed::BinarySensor(_) | Listed::Event(_) | Listed::Sensor(_) | Listed::TextSensor(_)
        )
    }

    /// This was `before` until the device introduced itself once more. What it
    /// said then still holds if it was only asleep: `before` has no state
    /// otherwise.
    pub fn goes_on_from(&mut self, before: Self) {
        self.pressed = before.pressed;
        self.happened = before.happened;
        if before.listed == self.listed {
            self.state = before.state;
        }
    }

    /// The device has said how it is.
    pub fn hears(&mut self, state: State) {
        if let State::Event(event) = &state {
            // The time is the state, so two of them never have the same one.
            let last = self.happened.as_ref().map(|(time, _)| *time);
            let next = last.map(|last| last + TimeDelta::milliseconds(1));
            let time = next.map_or_else(Utc::now, |next| next.max(Utc::now()));
            self.happened = Some((time, event.event_type.clone()));
        }
        self.state = Some(state).filter(is_known);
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
            (Listed::Event(listed), _) => {
                let (time, what) = self.happened.clone().unzip();
                set(&mut attributes, "event_types", json!(listed.event_types));
                set(&mut attributes, "event_type", json!(what));
                time.map(|time| time.to_rfc3339_opts(SecondsFormat::Millis, false))
            }
            (Listed::Valve(listed), state) => {
                shown::valve(listed, only!(state, Valve), &mut attributes)
            }
            (Listed::Text(listed), state) => {
                shown::text(listed, only!(state, Text), &mut attributes)
            }
            (Listed::Date(_), state) => shown::date(only!(state, Date)),
            (Listed::Time(_), state) => shown::time(only!(state, Time)),
            (Listed::DateTime(_), state) => shown::date_time(only!(state, DateTime)),
            (Listed::Update(_), state) => shown::update(only!(state, Update), &mut attributes),
            (Listed::WaterHeater(listed), state) => {
                shown::water_heater(listed, only!(state, WaterHeater), &mut attributes)
            }
            (Listed::AlarmControlPanel(listed), state) => {
                shown::alarm(listed, only!(state, AlarmControlPanel), &mut attributes)
            }
            (Listed::MediaPlayer(listed), state) => {
                let state = only!(state, MediaPlayer);
                shown::media_player(listed, self.version, state, &mut attributes)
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
            Listed::Event(listed) => (&*listed.device_class, ""),
            Listed::Update(listed) => (&*listed.device_class, ""),
            Listed::Valve(listed) => (&*listed.device_class, ""),
            Listed::MediaPlayer(_) => ("speaker", ""),
            Listed::Climate(_)
            | Listed::Fan(_)
            | Listed::Light(_)
            | Listed::Lock(_)
            | Listed::Select(_)
            | Listed::AlarmControlPanel(_)
            | Listed::Date(_)
            | Listed::DateTime(_)
            | Listed::Text(_)
            | Listed::Time(_)
            | Listed::WaterHeater(_) => ("", ""),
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

    /// The message for the device when the home asks for `command`. The home
    /// has seen to it that the thing can do it, by what it reports.
    ///
    /// # Errors
    /// The home cannot know everything, and this says what is wrong then.
    pub fn message(&self, command: &Command) -> Result<Message, ControlError> {
        let state = &self.state;
        match (&self.listed, command) {
            (Listed::Switch(listed), Command::TurnOn(_) | Command::TurnOff(_)) => {
                let command = SwitchCommandRequest {
                    key: listed.key,
                    state: matches!(command, Command::TurnOn(_)),
                    device_id: listed.device_id,
                };
                Ok(command.body())
            }
            (Listed::Light(listed), Command::TurnOn(on)) => {
                Ok(light::on(listed, only!(state, Light), on))
            }
            (Listed::Light(listed), Command::TurnOff(off)) => Ok(light::off(listed, *off)),
            (Listed::Cover(listed), Command::Cover(command)) => {
                Ok(cover::message(listed, *command))
            }
            (Listed::Lock(listed), Command::Lock(command, code)) => {
                lock::message(listed, *command, code.as_ref())
            }
            (Listed::Climate(listed), Command::Climate(command)) => {
                climate::message(listed, self.version, only!(state, Climate), command)
            }
            (Listed::Fan(listed), Command::Fan(command)) => fan::message(listed, command),
            (Listed::Button(listed), Command::Press) => {
                let command = ButtonCommandRequest {
                    key: listed.key,
                    device_id: listed.device_id,
                };
                Ok(command.body())
            }
            (Listed::Number(listed), Command::Number(value)) => {
                Ok(settings::set_number(listed, *value))
            }
            (Listed::Select(listed), Command::Select(option)) => {
                Ok(settings::choose(listed, option))
            }
            (Listed::Valve(listed), Command::Valve(command)) => {
                Ok(commands::valve(listed, *command))
            }
            (Listed::Text(listed), Command::Text(text)) => Ok(commands::text(listed, text)),
            (Listed::Date(listed), Command::Date(date)) => commands::date(listed, *date),
            (Listed::Time(listed), Command::Time(time)) => Ok(commands::time(listed, *time)),
            (Listed::DateTime(listed), Command::DateTime(moment)) => {
                commands::date_time(listed, *moment)
            }
            (Listed::Update(listed), Command::Install(_)) => Ok(commands::install(listed)),
            (Listed::WaterHeater(listed), Command::WaterHeater(command)) => {
                commands::water_heater(listed, command)
            }
            (Listed::AlarmControlPanel(listed), Command::Alarm(command, code)) => {
                Ok(commands::alarm(listed, *command, code.as_ref()))
            }
            (Listed::MediaPlayer(listed), Command::MediaPlayer(command)) => {
                commands::media_player(listed, command)
            }
            _ => Err(ControlError::NotSupported),
        }
    }
}

/// Whether the device knows how the thing is. Home Assistant does not look at
/// this for these three, and shows a switch as off.
const fn is_known(state: &State) -> bool {
    !matches!(
        state,
        State::Switch(SwitchStateResponse {
            missing_state: true,
            ..
        }) | State::Climate(ClimateStateResponse {
            missing_state: true,
            ..
        }) | State::WaterHeater(WaterHeaterStateResponse {
            missing_state: true,
            ..
        })
    )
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

#[cfg(test)]
mod tests {
    use super::{Identity, Thing, describe};
    use crate::adapter::mac::{MacAddress, NoMacAddress};
    use crate::adapter::session::Version;
    use crate::messages::{
        DeviceInfoResponse, EventResponse, ListEntitiesCoverResponse, ListEntitiesEventResponse,
        ListEntitiesLightResponse, ListEntitiesSensorResponse, ListEntitiesSwitchResponse, Listed,
        State, SubDevice,
    };
    use serde_json::json;

    fn thing(listed: Listed) -> Thing {
        Thing::new(listed, Version(1, 21))
    }

    /// Newer devices leave the object id out. For a thing without a name it is
    /// made of the name for people, else of the other one, and of nothing when
    /// that ends with the end of the address.
    #[test]
    fn a_thing_without_a_name_has_the_id_it_always_had() -> Result<(), NoMacAddress> {
        let mac: MacAddress = "00:00:5E:00:53:32".parse()?;
        for (name, friendly_name, object_id) in [
            ("lamp-2", "Reading Lamp", "reading_lamp"),
            ("lamp-2", "", "lamp-2"),
            ("lamp-005332", "", ""),
            ("lamp-005332", "Lamp", "lamp"),
        ] {
            let info = DeviceInfoResponse {
                name: name.to_owned(),
                friendly_name: friendly_name.to_owned(),
                ..DeviceInfoResponse::default()
            };
            let listed = Listed::Switch(ListEntitiesSwitchResponse::default());
            let unique_id = describe(&listed, &info, Identity { mac, known_as: mac }).unique_id;
            assert_eq!(unique_id, format!("00:00:5E:00:53:32-switch-{object_id}"));
        }
        Ok(())
    }

    /// It is called like the device behind this one that it belongs to, or like
    /// this one if that is not in the list.
    #[test]
    fn a_thing_without_a_name_behind_another_device() -> Result<(), NoMacAddress> {
        let mac: MacAddress = "00:00:5E:00:53:32".parse()?;
        let info = DeviceInfoResponse {
            friendly_name: "Reading Lamp".to_owned(),
            devices: vec![SubDevice {
                device_id: 3,
                name: "Night Light".to_owned(),
                ..SubDevice::default()
            }],
            ..DeviceInfoResponse::default()
        };
        for (device_id, expected) in [(3, "night_light@3"), (4, "reading_lamp@4")] {
            let listed = Listed::Switch(ListEntitiesSwitchResponse {
                device_id,
                ..ListEntitiesSwitchResponse::default()
            });
            let unique_id = describe(&listed, &info, Identity { mac, known_as: mac }).unique_id;
            assert_eq!(unique_id, format!("{mac}-switch-{expected}"));
        }
        Ok(())
    }

    /// The time is the state, and each of them counts for the rules.
    #[test]
    fn each_time_a_bell_rings_is_another_one() {
        let mut bell = thing(Listed::Event(ListEntitiesEventResponse::default()));
        let mut times = Vec::new();
        for _ in 0..100 {
            bell.hears(State::Event(EventResponse::default()));
            times.push(bell.shown().0);
        }
        assert!(times.is_sorted_by(|before, now| before < now), "{times:?}");
    }

    /// Older devices do not say whether a door can stop. It can.
    #[test]
    fn an_old_door_can_be_stopped() {
        let listed = Listed::Cover(ListEntitiesCoverResponse::default());
        for (minor, features) in [(7, 1 | 2 | 8), (8, 1 | 2)] {
            let (_, shown) = Thing::new(listed.clone(), Version(1, minor)).shown();
            assert_eq!(shown["supported_features"], json!(features), "1.{minor}");
        }
    }

    #[test]
    fn a_sensor_says_what_kind_of_number_it_has() {
        for (state_class, legacy_last_reset_type, expected) in [
            (0, 0, None),
            (1, 0, Some("measurement")),
            // What only grows was said like that once.
            (1, 2, Some("total_increasing")),
            (2, 0, Some("total_increasing")),
            (3, 0, Some("total")),
            (4, 0, Some("measurement_angle")),
            (5, 0, None),
        ] {
            let sensor = thing(Listed::Sensor(ListEntitiesSensorResponse {
                state_class,
                legacy_last_reset_type,
                ..ListEntitiesSensorResponse::default()
            }));
            let (_, attributes) = sensor.shown();
            let shown = attributes.get("state_class").cloned();
            assert_eq!(shown, expected.map(|class| json!(class)), "{state_class}");
        }
    }

    /// White is a mode next to others. A light that has nothing else goes on
    /// and off, and so does one that says nothing.
    #[test]
    fn white_alone_is_no_color_mode() {
        for supported_color_modes in [vec![7], Vec::new()] {
            let light = thing(Listed::Light(ListEntitiesLightResponse {
                supported_color_modes,
                ..ListEntitiesLightResponse::default()
            }));
            let (_, attributes) = light.shown();
            assert_eq!(attributes["supported_color_modes"], json!(["onoff"]));
        }
    }
}
