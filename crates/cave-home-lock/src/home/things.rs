// SPDX-License-Identifier: Apache-2.0
//! What a device says about itself, and what the home shows of it.
//!
//! The entities, their classes and their ids are those of Home Assistant
//! (`components/nuki`, the release is in `parity.manifest.toml`), with the
//! differences that the documentation of [`home`](super) lists.

use super::codes::{self, CONTINUOUS, Door, Kind, NukiId};
use super::story::Deed;
use super::words::{Part, who};
use crate::Lang;
use crate::code::{MAX_CODE_LEN, MIN_CODE_LEN};
use cave_home_hub::{Attributes, DeviceInfo, NewEntity, feature};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The name of the adapter in the home.
pub const PLATFORM: &str = "nuki";

/// Everything a device has said that counts at the moment. What is `None` it has
/// not said, or nobody understands it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub id: NukiId,
    pub kind: Kind,
    pub model: &'static str,
    pub name: String,
    pub firmware: Option<String>,
    /// Whether somebody could ask it something now.
    pub is_there: bool,
    pub state: Option<u8>,
    pub mode: Option<u8>,
    pub door: Option<u8>,
    pub battery_percent: Option<u8>,
    pub battery_critical: Option<bool>,
    pub battery_charging: Option<bool>,
    pub door_sensor_battery_critical: Option<bool>,
    pub keypad_battery_critical: Option<bool>,
}

impl Report {
    /// The number of the state for the [`Story`](super::story::Story): that of
    /// an Opener that opens for everybody is the one of an Opener that opens
    /// for the next one.
    pub fn moved_to(&self) -> Option<u8> {
        let is_open = self.kind == Kind::Opener && self.mode == Some(CONTINUOUS);
        self.state.map(|state| match state {
            1 if is_open => 3,
            other => other,
        })
    }
}

/// How the household wants to see its locks.
#[derive(Debug, Clone, Default)]
pub struct Looks {
    pub language: Lang,
    /// The names of the people behind the numbers of the locks.
    pub people: BTreeMap<u32, String>,
    /// Whether a code is needed for unlocking.
    pub needs_code: bool,
}

/// The things of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Which {
    Lock,
    Door,
    BatteryLevel,
    BatteryCritical,
    BatteryCharging,
    DoorSensorBattery,
    KeypadBattery,
    Ring,
}

impl Which {
    pub const ALL: [Self; 8] = [
        Self::Lock,
        Self::Door,
        Self::BatteryLevel,
        Self::BatteryCritical,
        Self::BatteryCharging,
        Self::DoorSensorBattery,
        Self::KeypadBattery,
        Self::Ring,
    ];

    pub const fn domain(self) -> &'static str {
        match self {
            Self::Lock => "lock",
            Self::BatteryLevel => "sensor",
            Self::Ring => "event",
            _ => "binary_sensor",
        }
    }

    const fn part(self) -> Part {
        match self {
            Self::Lock | Self::Door => Part::Itself,
            Self::BatteryLevel | Self::BatteryCritical => Part::Battery,
            Self::BatteryCharging => Part::BatteryCharging,
            Self::DoorSensorBattery => Part::DoorSensorBattery,
            Self::KeypadBattery => Part::KeypadBattery,
            Self::Ring => Part::Ring,
        }
    }

    pub fn unique_id(self, id: NukiId) -> String {
        let suffix = match self {
            Self::Lock => return id.to_string(),
            Self::Door => "doorsensor",
            Self::BatteryLevel => "battery_level",
            Self::BatteryCritical => "battery_critical",
            Self::BatteryCharging => "battery_charging",
            Self::DoorSensorBattery => "doorsensor_battery_critical",
            Self::KeypadBattery => "keypad_battery_critical",
            Self::Ring => "ring",
        };
        format!("{id}_{suffix}")
    }

    /// Whether a device that says `report` has it.
    pub fn is_of(self, report: &Report) -> bool {
        let has_sensor = report
            .door
            .is_some_and(|door| codes::door(door) != Door::NoSensor);
        let is_lock = report.kind == Kind::Lock;
        match self {
            Self::Lock => true,
            Self::Ring => !is_lock,
            Self::Door => is_lock && has_sensor,
            Self::DoorSensorBattery => {
                is_lock && has_sensor && report.door_sensor_battery_critical.is_some()
            }
            Self::BatteryLevel => is_lock && report.battery_percent.is_some(),
            Self::BatteryCharging => is_lock && report.battery_charging.is_some(),
            Self::BatteryCritical => report.battery_critical.is_some(),
            // A lock without a keypad says that the battery of its keypad is
            // fine. So there is a keypad when it is not.
            Self::KeypadBattery => is_lock && report.keypad_battery_critical == Some(true),
        }
    }

    /// Whether a device of this kind can have it.
    pub fn fits(self, kind: Kind) -> bool {
        match self {
            Self::Lock | Self::BatteryCritical => true,
            Self::Ring => kind == Kind::Opener,
            _ => kind == Kind::Lock,
        }
    }

    /// Whether something can be said about it now. A sensor that somebody has
    /// taken off the door has nothing to say.
    pub fn is_there(self, report: &Report) -> bool {
        let is_off = report
            .door
            .is_some_and(|door| codes::door(door) == Door::NoSensor);
        let is_at_the_door = matches!(self, Self::Door | Self::DoorSensorBattery);
        report.is_there && !(is_at_the_door && is_off)
    }

    pub fn entity(self, report: &Report, language: Lang) -> NewEntity {
        let id = report.id.to_string();
        NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: self.unique_id(report.id),
            domain: self.domain().to_owned(),
            name: self.part().name(&report.name, language),
            device: Some(DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), id.clone())],
                manufacturer: Some("Nuki Home Solutions GmbH".to_owned()),
                model: Some(report.model.to_owned()),
                name: Some(report.name.clone()),
                sw_version: report.firmware.clone(),
                serial_number: Some(id),
                ..DeviceInfo::default()
            }),
        }
    }

    /// Its state and its attributes. `behind` is whoever has moved the bolt.
    /// `None` for a bell, which has no state but the last ring.
    pub fn state(
        self,
        report: &Report,
        behind: Option<Deed>,
        looks: &Looks,
    ) -> Option<(String, Attributes)> {
        let class = |class: &str| Attributes::from([entry("device_class", class)]);
        let is_on = |is_on: Option<bool>| on_or_off(is_on).to_owned();
        Some(match self {
            Self::Lock => lock(report, behind, looks),
            Self::Ring => return None,
            Self::Door => {
                let door = report.door.map(codes::door);
                let is_open = match door {
                    Some(Door::Open) => Some(true),
                    Some(Door::Closed) => Some(false),
                    Some(Door::Unknown | Door::NoSensor) | None => None,
                };
                (is_on(is_open), class("door"))
            }
            Self::BatteryLevel => {
                let percent = report.battery_percent;
                let mut attributes = class("battery");
                attributes.extend([
                    entry("state_class", "measurement"),
                    entry("unit_of_measurement", "%"),
                ]);
                let state = percent.map_or_else(|| UNKNOWN.to_owned(), |number| number.to_string());
                (state, attributes)
            }
            Self::BatteryCritical => (is_on(report.battery_critical), class("battery")),
            Self::BatteryCharging => (is_on(report.battery_charging), class("battery_charging")),
            Self::DoorSensorBattery => {
                let is_low = report.door_sensor_battery_critical;
                (is_on(is_low), class("battery"))
            }
            Self::KeypadBattery => (is_on(report.keypad_battery_critical), class("battery")),
        })
    }
}

const UNKNOWN: &str = "unknown";

const fn on_or_off(is_on: Option<bool>) -> &'static str {
    match is_on {
        Some(true) => "on",
        Some(false) => "off",
        None => UNKNOWN,
    }
}

fn entry(name: &str, value: impl Into<Value>) -> (String, Value) {
    (name.to_owned(), value.into())
}

/// The form of a code that this home takes, for a call that has one. One
/// without a code is of that form too: nobody needs a code to lock the door.
/// Whether unlocking has the right one, the adapter says.
fn code_format() -> String {
    format!("^(?:[0-9]{{{MIN_CODE_LEN},{MAX_CODE_LEN}}})?$")
}

fn lock(report: &Report, behind: Option<Deed>, looks: &Looks) -> (String, Attributes) {
    let mut attributes = Attributes::from([entry("supported_features", feature::lock::OPEN)]);
    if looks.needs_code {
        attributes.extend([entry("code_format", code_format())]);
    }
    if report.kind == Kind::Opener {
        let is_continuous = report.mode.map(|mode| mode == CONTINUOUS);
        attributes.extend([entry("continuous_mode", json!(is_continuous))]);
    }
    let state = report.state;
    let state = state.and_then(|state| codes::state(report.kind, state, report.mode));
    if let Some(deed) = behind.filter(|_| state.is_some()) {
        let person = deed.person.and_then(|person| looks.people.get(&person));
        let name = who(deed.way, person.map(String::as_str), looks.language);
        attributes.extend([
            entry("changed_by", name),
            entry("last_action", deed.action.name()),
            entry("last_action_by", deed.way.name()),
        ]);
        let numbers = [
            ("last_action_user", deed.person),
            ("last_action_code", deed.code),
        ];
        let known = numbers
            .into_iter()
            .filter_map(|(name, number)| Some(entry(name, number?)));
        attributes.extend(known);
    }
    (state.unwrap_or(UNKNOWN).to_owned(), attributes)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::home::codes::Action;
    use crate::home::story::Way;

    /// A lock with everything it can have, but a keypad.
    pub fn front_door() -> Report {
        Report {
            id: NukiId(0x2B00_F1C4),
            kind: Kind::Lock,
            model: "Smart Lock",
            name: "Front door".to_owned(),
            firmware: Some("4.9.3".to_owned()),
            is_there: true,
            state: Some(1),
            mode: Some(2),
            door: Some(2),
            battery_percent: Some(74),
            battery_critical: Some(false),
            battery_charging: Some(false),
            door_sensor_battery_critical: Some(false),
            keypad_battery_critical: Some(false),
        }
    }

    fn things(report: &Report) -> Vec<Which> {
        let all = Which::ALL.into_iter();
        all.filter(|which| which.is_of(report)).collect()
    }

    fn state(which: Which, report: &Report) -> Option<String> {
        let (state, _) = which.state(report, None, &Looks::default())?;
        Some(state)
    }

    #[test]
    fn a_lock_has_what_it_talks_about() {
        let all = front_door();
        assert_eq!(
            things(&all),
            [
                Which::Lock,
                Which::Door,
                Which::BatteryLevel,
                Which::BatteryCritical,
                Which::BatteryCharging,
                Which::DoorSensorBattery,
            ]
        );
        for sensor in [None, Some(0), Some(1)] {
            let without = Report {
                door: sensor,
                ..front_door()
            };
            let things = things(&without);
            assert!(!things.contains(&Which::Door), "{sensor:?}");
            assert!(!things.contains(&Which::DoorSensorBattery), "{sensor:?}");
        }
        let keypad = Report {
            keypad_battery_critical: Some(true),
            ..front_door()
        };
        assert!(things(&keypad).contains(&Which::KeypadBattery));
        let quiet = Report {
            door: None,
            battery_percent: None,
            battery_critical: None,
            battery_charging: None,
            ..front_door()
        };
        assert_eq!(things(&quiet), [Which::Lock]);
        let opener = Report {
            kind: Kind::Opener,
            ..front_door()
        };
        let expected = [Which::Lock, Which::BatteryCritical, Which::Ring];
        assert_eq!(things(&opener), expected);
    }

    #[test]
    fn what_a_sensor_does_not_know_is_unknown() {
        for (door, word) in [
            (2, "off"),
            (3, "on"),
            (4, "unknown"),
            (5, "unknown"),
            (16, "unknown"),
            (240, "unknown"),
            (255, "unknown"),
        ] {
            let report = Report {
                door: Some(door),
                ..front_door()
            };
            assert_eq!(state(Which::Door, &report).as_deref(), Some(word), "{door}");
        }
        let nothing = Report {
            state: None,
            battery_percent: None,
            battery_critical: None,
            ..front_door()
        };
        for which in [Which::Lock, Which::BatteryLevel, Which::BatteryCritical] {
            assert_eq!(
                state(which, &nothing).as_deref(),
                Some("unknown"),
                "{which:?}"
            );
        }
    }

    #[test]
    fn whoever_was_at_the_door_is_in_the_attributes() {
        let deed = Deed {
            action: Action::Unlock,
            way: Way::Keypad,
            person: Some(40_001),
            code: Some(7001),
        };
        let mut looks = Looks::default();
        let (_, attributes) = lock(&front_door(), Some(deed), &looks);
        let expected = json!({
            "supported_features": 1,
            "changed_by": "Code at the keypad",
            "last_action": "unlock",
            "last_action_by": "keypad",
            "last_action_user": 40_001,
            "last_action_code": 7001,
        });
        assert_eq!(json!(attributes), expected);
        looks.people.insert(40_001, "Ada".to_owned());
        let (_, attributes) = lock(&front_door(), Some(deed), &looks);
        assert_eq!(attributes["changed_by"], "Ada");
        // Of a state nobody knows, nobody is behind.
        let unknown = Report {
            state: Some(0),
            ..front_door()
        };
        let (_, attributes) = lock(&unknown, Some(deed), &looks);
        assert_eq!(json!(attributes), json!({ "supported_features": 1 }));
    }

    #[test]
    fn an_opener_that_opens_for_everybody_has_moved() {
        for (kind, state, mode, moved_to) in [
            (Kind::Opener, 1, 3, 3),
            (Kind::Opener, 1, 2, 1),
            (Kind::Opener, 5, 3, 5),
            (Kind::Lock, 1, 3, 1),
        ] {
            let report = Report {
                kind,
                state: Some(state),
                mode: Some(mode),
                ..front_door()
            };
            assert_eq!(report.moved_to(), Some(moved_to), "{kind:?} {state} {mode}");
        }
    }
}
