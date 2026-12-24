// SPDX-License-Identifier: Apache-2.0
//! What a Somfy box says: its devices, and what happens.
//!
//! The fields are those of Somfy's description of the local API and of
//! `models.py` of `pyoverkiz` (MIT). One thing that cannot be
//! read is left out, and the rest counts.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Everything the box knows.
#[derive(Debug, Default)]
pub struct Setup {
    pub devices: Vec<Device>,
    /// The names of the rooms by their ids. The local API has none at the time
    /// of writing.
    pub rooms: BTreeMap<String, String>,
}

/// One device behind the box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// What it is told by from all others: `io://1234-1234-1234/12345678#1`.
    pub url: String,
    /// The name in the app.
    pub label: String,
    /// What it is, roughly and exactly: `Awning`, `PositionableHorizontalAwning`.
    pub class: String,
    pub widget: String,
    /// What it can be asked for, and how many parameters that takes.
    pub commands: BTreeMap<String, u64>,
    /// What it can say about itself, whether it has or not.
    pub known: BTreeSet<String>,
    pub states: BTreeMap<String, Value>,
    pub attributes: BTreeMap<String, Value>,
    pub is_available: bool,
    /// Whether the box it is behind can be reached. A box that speaks for
    /// another one keeps saying what it knew last.
    pub has_its_box: bool,
    /// Whether it moves something, and the box does not say yet what it can be
    /// asked for.
    pub is_mute: bool,
    pub room: Option<String>,
}

impl Setup {
    pub fn read(said: &Value) -> Option<Self> {
        let devices = said["devices"].as_array()?;
        let mut rooms = BTreeMap::new();
        let mut places = vec![&said["rootPlace"]];
        while let Some(place) = places.pop() {
            if let (Some(id), Some(name)) = (text(&place["oid"]), text(&place["label"])) {
                rooms.insert(id, name);
            }
            places.extend(place["subPlaces"].as_array().into_iter().flatten());
        }
        let boxes = said["gateways"].as_array().into_iter().flatten();
        let away: Vec<String> = boxes
            .filter(|one| one["alive"].as_bool() == Some(false))
            .filter_map(|one| text(&one["gatewayId"]))
            .collect();
        let mut devices: Vec<Device> = devices.iter().filter_map(Device::read).collect();
        for device in &mut devices {
            device.has_its_box = !away.iter().any(|one| one == device.gateway());
        }
        Some(Self { devices, rooms })
    }
}

impl Device {
    fn read(said: &Value) -> Option<Self> {
        let url = text(&said["deviceURL"]).filter(|url| url.contains("://"))?;
        let about = &said["definition"];
        let names = |list: &Value, fields: [&str; 2]| -> BTreeSet<String> {
            let list = list.as_array().into_iter().flatten();
            list.filter_map(|one| fields.iter().find_map(|field| text(&one[*field])))
                .collect()
        };
        let either = |own: &str, common: &str| text(&said[own]).or_else(|| text(&about[common]));
        Some(Self {
            label: text(&said["label"]).unwrap_or_else(|| url.clone()),
            class: either("uiClass", "uiClass").unwrap_or_default(),
            widget: either("widget", "widgetName").unwrap_or_default(),
            commands: about["commands"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|one| {
                    let name = text(&one["commandName"]).or_else(|| text(&one["name"]))?;
                    Some((name, one["nparams"].as_u64().unwrap_or_default()))
                })
                .collect(),
            known: names(&about["states"], ["qualifiedName", "name"]),
            states: named_values(&said["states"]),
            attributes: named_values(&said["attributes"]),
            is_available: said["available"].as_bool().unwrap_or(true),
            has_its_box: true,
            is_mute: false,
            room: text(&said["placeOID"]),
            url,
        })
    }

    /// Whether the box says what it is and what it can do. One that has just
    /// started does not yet. What only measures can do nothing at any time.
    pub fn is_whole(&self) -> bool {
        let has_kind = !self.class.is_empty() || !self.widget.is_empty();
        has_kind && !self.commands.is_empty()
    }

    /// It is still what it was `before`, and can do the same.
    pub fn is_still(&mut self, before: &Self) {
        self.class.clone_from(&before.class);
        self.widget.clone_from(&before.widget);
        self.commands.clone_from(&before.commands);
        self.known.clone_from(&before.known);
    }

    /// The part before the number of a device with several parts.
    pub fn base(&self) -> &str {
        self.url
            .split_once('#')
            .map_or(self.url.as_str(), |(base, _)| base)
    }

    /// Whether it is one of the further parts of a device.
    pub fn is_a_part(&self) -> bool {
        self.url.contains('#') && !self.url.ends_with("#1")
    }

    /// The way it is spoken to: `io`, `rts`.
    pub fn protocol(&self) -> &str {
        self.url
            .split_once("://")
            .map_or("", |(protocol, _)| protocol)
    }

    /// The number of the box it is behind.
    pub fn gateway(&self) -> &str {
        let rest = self.url.split_once("://").map_or("", |(_, rest)| rest);
        rest.split('/').next().unwrap_or_default()
    }

    pub fn can(&self, command: &str) -> bool {
        self.commands.contains_key(command)
    }

    /// Whether it can say `state`, or has.
    pub fn has(&self, state: &str) -> bool {
        self.known.contains(state) || self.states.contains_key(state)
    }

    pub fn word(&self, state: &str) -> Option<&str> {
        self.states.get(state)?.as_str()
    }

    pub fn number(&self, state: &str) -> Option<f64> {
        number(self.states.get(state)?)
    }

    pub fn is_true(&self, state: &str) -> bool {
        match self.states.get(state) {
            Some(Value::Bool(is_so)) => *is_so,
            Some(Value::String(word)) => word.eq_ignore_ascii_case("true"),
            _ => false,
        }
    }

    /// Whether it can be reached. The local API says of some devices that they
    /// cannot and is wrong; their state says better then (`available` in
    /// `entity.py` of `overkiz`).
    pub fn is_there(&self) -> bool {
        let is_there = self.is_available || self.word("core:StatusState") == Some("available");
        is_there && self.has_its_box && !self.is_mute
    }
}

/// How something the box does is going.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// It has not begun, or is on its way to the motor.
    Waiting,
    /// The motor does it.
    Running,
    Done,
    /// It has ended before it was done, for a reason with a number, a word, or
    /// neither.
    Failed(Option<i64>, String),
}

/// Something that has happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A device says how it is.
    States(String, BTreeMap<String, Value>),
    Available(String, bool),
    /// This device is new, or is announced once more because the box has
    /// started anew.
    Created(String),
    /// There is another name for one, say.
    Changed,
    /// The box with this number can be reached, or not.
    Box(String, bool),
    /// Somebody has the box do these commands with these devices under this id.
    Registered(String, Vec<(String, String)>),
    Removed(String),
    /// What the box does under this id.
    Execution(String, Progress),
}

impl Event {
    pub fn read(said: &Value) -> Option<Self> {
        let device = || text(&said["deviceURL"]);
        Some(match said["name"].as_str()? {
            "DeviceStateChangedEvent" => {
                Self::States(device()?, named_values(&said["deviceStates"]))
            }
            "DeviceAvailableEvent" => Self::Available(device()?, true),
            "DeviceUnavailableEvent" | "DeviceDisabledEvent" => Self::Available(device()?, false),
            "DeviceCreatedEvent" => Self::Created(device()?),
            "DeviceUpdatedEvent" => Self::Changed,
            "GatewayDownEvent" => Self::Box(text(&said["gatewayId"])?, false),
            "GatewayAliveEvent" => Self::Box(text(&said["gatewayId"])?, true),
            "ExecutionRegisteredEvent" => {
                let actions = said["actions"].as_array().into_iter().flatten();
                let commands = actions.flat_map(|action| {
                    let commands = action["commands"].as_array().into_iter().flatten();
                    commands.filter_map(|command| {
                        Some((text(&action["deviceURL"])?, text(&command["name"])?))
                    })
                });
                Self::Registered(text(&said["execId"])?, commands.collect())
            }
            "DeviceRemovedEvent" => Self::Removed(device()?),
            "ExecutionStateChangedEvent" => {
                let progress = match said["newState"].as_str()? {
                    "COMPLETED" => Progress::Done,
                    "FAILED" => failure(said),
                    "IN_PROGRESS" => Progress::Running,
                    _ => Progress::Waiting,
                };
                Self::Execution(text(&said["execId"])?, progress)
            }
            _ => return None,
        })
    }
}

/// Why something has failed. What the motor says is better than what the box
/// makes of it.
fn failure(said: &Value) -> Progress {
    let commands = said["failedCommands"].as_array();
    let command = commands.and_then(|commands| commands.first());
    let places = [command, Some(said)];
    let code = places.iter().flatten().find_map(|place| {
        let code = place["failureTypeCode"].as_i64();
        code.filter(|code| *code > 0)
    });
    let word = places
        .iter()
        .flatten()
        .find_map(|place| text(&place["failureType"]).filter(|word| word != "NO_FAILURE"));
    Progress::Failed(code, word.unwrap_or_default())
}

fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// A number, also one that stands in quotes or has a percent sign.
pub fn number(value: &Value) -> Option<f64> {
    let number = match value {
        Value::String(text) => text.trim().trim_end_matches('%').trim().parse().ok()?,
        value => value.as_f64()?,
    };
    number.is_finite().then_some(number)
}

fn named_values(list: &Value) -> BTreeMap<String, Value> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(|one| {
        let value = one.get("value").filter(|value| !value.is_null())?;
        Some((text(&one["name"])?, value.clone()))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_device_is_read_with_what_there_is_of_it() -> TestResult {
        let said = json!({ "devices": [
            {
                "deviceURL": "io://1234-1234-1234/1#2",
                "label": " Terrace ",
                "available": false,
                "definition": {
                    "uiClass": "Awning",
                    "widgetName": "PositionableHorizontalAwning",
                    "commands": [{ "commandName": "deploy", "nparams": 0 }, {}, 3],
                    "states": [{ "name": "core:DeploymentState" }],
                },
                "states": [
                    { "name": "core:DeploymentState", "type": 1, "value": "20" },
                    { "name": "core:StatusState", "type": 3, "value": "available" },
                    { "name": "core:NameState" },
                ],
            },
            { "label": "without an address" },
            "nothing",
            { "deviceURL": "rts://1234-1234-1234/2" },
        ]});
        let setup = Setup::read(&said).ok_or("no setup")?;
        assert_eq!(setup.devices.len(), 2);
        let device = &setup.devices[0];
        assert_eq!(device.label, "Terrace");
        assert_eq!(device.base(), "io://1234-1234-1234/1");
        assert_eq!(device.protocol(), "io");
        assert!(device.is_a_part() && device.can("deploy") && device.is_there());
        assert_eq!(device.number("core:DeploymentState"), Some(20.0));
        assert_eq!(device.states.len(), 2);
        assert_eq!(setup.devices[1].label, "rts://1234-1234-1234/2");
        assert!(Setup::read(&json!([])).is_none());
        Ok(())
    }

    #[test]
    fn rooms_are_found_below_one_another() -> TestResult {
        let said = json!({ "devices": [], "rootPlace": {
            "oid": "a", "label": "House", "subPlaces": [
                { "oid": "b", "label": "Terrace", "subPlaces": [] }, { "oid": "c" },
            ],
        }});
        let rooms = Setup::read(&said).ok_or("no setup")?.rooms;
        let rooms: Vec<_> = rooms.iter().map(|(id, name)| (&**id, &**name)).collect();
        assert_eq!(rooms, [("a", "House"), ("b", "Terrace")]);
        Ok(())
    }

    #[test]
    fn what_has_happened_is_read() {
        let url = "io://1/2";
        let execution = |state: &str, more: Value| {
            let mut said = json!({
                "name": "ExecutionStateChangedEvent", "execId": "x", "newState": state,
            });
            if let (Some(said), Value::Object(more)) = (said.as_object_mut(), more) {
                said.extend(more);
            }
            Event::read(&said)
        };
        let is = |progress| Some(Event::Execution("x".to_owned(), progress));
        assert_eq!(execution("TRANSMITTED", json!({})), is(Progress::Waiting));
        assert_eq!(execution("IN_PROGRESS", json!({})), is(Progress::Running));
        assert_eq!(execution("COMPLETED", json!({})), is(Progress::Done));
        // The motor knows better.
        let failed = json!({
            "failureTypeCode": 12, "failureType": "ERROR_WHILE_EXECUTING",
            "failedCommands": [{ "deviceURL": url, "failureType": "PRIORITY_LOCK__WIND" }],
        });
        assert_eq!(
            execution("FAILED", failed),
            is(Progress::Failed(Some(12), "PRIORITY_LOCK__WIND".to_owned()))
        );
        assert_eq!(
            execution("FAILED", json!({ "failureTypeCode": 0 })),
            is(Progress::Failed(None, String::new()))
        );
        for (said, expected) in [
            (
                json!({ "name": "DeviceUnavailableEvent", "deviceURL": url }),
                Some(Event::Available(url.to_owned(), false)),
            ),
            (
                json!({ "name": "DeviceUpdatedEvent" }),
                Some(Event::Changed),
            ),
            (json!({ "name": "DeviceRemovedEvent" }), None),
            (json!({ "name": "SomethingElseEvent" }), None),
            (json!(7), None),
        ] {
            assert_eq!(Event::read(&said), expected);
        }
    }

    #[test]
    fn a_number_is_one_in_quotes_as_well() {
        assert_eq!(number(&json!("55%")), Some(55.0));
        assert_eq!(number(&json!(3.5)), Some(3.5));
        for odd in [json!("NaN"), json!("full"), json!(true), json!(null)] {
            assert_eq!(number(&odd), None, "{odd}");
        }
    }
}
