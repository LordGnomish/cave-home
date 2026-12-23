// SPDX-License-Identifier: Apache-2.0
//! What a robot can be asked for, and how it is said: as a request to its
//! address, and as a message to a broker.
//!
//! From `backend/lib/webserver/capabilityRouters` and
//! `backend/lib/mqtt/capabilities` of Valetudo.

use super::facts::{Part, Quiet};
use crate::map::Zone;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    Start,
    Stop,
    Pause,
    Home,
    Locate,
    Fan(String),
    Water(String),
    Mode(String),
    Rooms {
        /// By their ids, at least one.
        ids: Vec<String>,
        rounds: u32,
        in_order: bool,
    },
    Zones {
        /// In centimetres of its map, at least one.
        zones: Vec<Zone>,
        rounds: u32,
    },
    GoTo {
        x: i32,
        y: i32,
    },
    /// This part is new, or clean again.
    Reset(Part),
    Quiet(ChangeOfQuiet),
    Carpet(bool),
    EmptyDock,
    /// Start or stop.
    WashMop(bool),
    DryMop(bool),
}

/// What is to be different. The rest stays as the robot has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeOfQuiet {
    On(bool),
    /// In UTC, as in [`Quiet`].
    From(u16),
    Until(u16),
}

impl ChangeOfQuiet {
    pub const fn of(self, before: Quiet) -> Quiet {
        match self {
            Self::On(is_on) => Quiet { is_on, ..before },
            Self::From(from) => Quiet { from, ..before },
            Self::Until(until) => Quiet { until, ..before },
        }
    }
}

const fn start_or_stop(is_start: bool) -> &'static str {
    if is_start { "start" } else { "stop" }
}

/// The corners of a zone, from the top left one clockwise. The map has its
/// origin at the top left.
fn corners(zone: Zone) -> Value {
    let (left, top, right, bottom) = zone.corners();
    json!({"points": {
        "pA": {"x": left, "y": top}, "pB": {"x": right, "y": top},
        "pC": {"x": right, "y": bottom}, "pD": {"x": left, "y": bottom},
    }})
}

/// `quiet` as Valetudo has it.
pub fn quiet_as_json(quiet: Quiet) -> Value {
    let time = |minutes: u16| json!({"hour": minutes / 60, "minute": minutes % 60});
    json!({"enabled": quiet.is_on, "start": time(quiet.from), "end": time(quiet.until)})
}

impl Order {
    /// The path below `capabilities/` and the body of the request. `None` for
    /// [`Order::Quiet`], for which the robot has to be asked first.
    pub fn request(&self) -> Option<(String, Value)> {
        let action = |name: &str, action: &str| (name.to_owned(), json!({"action": action}));
        let control = |word| action("BasicControlCapability", word);
        let preset = |name: &str, word: &str| (format!("{name}/preset"), json!({"name": word}));
        Some(match self {
            Self::Start => control("start"),
            Self::Stop => control("stop"),
            Self::Pause => control("pause"),
            Self::Home => control("home"),
            Self::Locate => action("LocateCapability", "locate"),
            Self::Fan(word) => preset("FanSpeedControlCapability", word),
            Self::Water(word) => preset("WaterUsageControlCapability", word),
            Self::Mode(word) => preset("OperationModeControlCapability", word),
            Self::Rooms { .. } => (
                "MapSegmentationCapability".to_owned(),
                self.with_action("start_segment_action"),
            ),
            Self::Zones { .. } => (
                "ZoneCleaningCapability".to_owned(),
                self.with_action("clean"),
            ),
            Self::GoTo { .. } => (
                "GoToLocationCapability".to_owned(),
                self.with_action("goto"),
            ),
            Self::Reset(part) => {
                let which = match part.which.as_str() {
                    "none" => String::new(),
                    which => format!("/{which}"),
                };
                let path = format!("ConsumableMonitoringCapability/{}{which}", part.kind);
                (path, json!({"action": "reset"}))
            }
            Self::Quiet(_) => return None,
            Self::Carpet(is_on) => action(
                "CarpetModeControlCapability",
                if *is_on { "enable" } else { "disable" },
            ),
            Self::EmptyDock => action("AutoEmptyDockManualTriggerCapability", "trigger"),
            Self::WashMop(starts) => action(
                "MopDockCleanManualTriggerCapability",
                start_or_stop(*starts),
            ),
            Self::DryMop(starts) => {
                action("MopDockDryManualTriggerCapability", start_or_stop(*starts))
            }
        })
    }

    /// The topic below that of the robot and what is published there. `None`
    /// for what Valetudo offers nothing for on a broker.
    pub fn message(&self) -> Option<(String, String)> {
        let set = |topic: &str, word: &str| (format!("{topic}/set"), word.to_owned());
        let control = |word| set("BasicControlCapability/operation", word);
        Some(match self {
            Self::Start => control("START"),
            Self::Stop => control("STOP"),
            Self::Pause => control("PAUSE"),
            Self::Home => control("HOME"),
            Self::Locate => set("LocateCapability/locate", "PERFORM"),
            Self::Fan(word) => set("FanSpeedControlCapability/preset", word),
            Self::Water(word) => set("WaterUsageControlCapability/preset", word),
            Self::Mode(word) => set("OperationModeControlCapability/preset", word),
            Self::Rooms { .. } => set(
                "MapSegmentationCapability/clean",
                &self.details().to_string(),
            ),
            Self::Zones { .. } => set("ZoneCleaningCapability/start", &self.details().to_string()),
            Self::GoTo { .. } => set("GoToLocationCapability/go", &self.details().to_string()),
            Self::Reset(part) => set(
                &format!("ConsumableMonitoringCapability/{}/reset", part.word()),
                "PERFORM",
            ),
            Self::Carpet(is_on) => set(
                "CarpetModeControlCapability/enabled",
                if *is_on { "ON" } else { "OFF" },
            ),
            Self::EmptyDock => set("AutoEmptyDockManualTriggerCapability/trigger", "PERFORM"),
            Self::Quiet(_) | Self::WashMop(_) | Self::DryMop(_) => return None,
        })
    }

    /// Where it is to go, which is the same both ways.
    fn details(&self) -> Value {
        match self {
            Self::Rooms {
                ids,
                rounds,
                in_order,
            } => {
                let mut details = json!({"segment_ids": ids, "iterations": rounds});
                if *in_order {
                    details["customOrder"] = json!(true);
                }
                details
            }
            Self::Zones { zones, rounds } => {
                let zones: Vec<Value> = zones.iter().map(|zone| corners(*zone)).collect();
                json!({"zones": zones, "iterations": rounds})
            }
            Self::GoTo { x, y } => json!({"coordinates": {"x": x, "y": y}}),
            _ => json!({}),
        }
    }

    fn with_action(&self, action: &str) -> Value {
        let mut details = self.details();
        details["action"] = json!(action);
        details
    }

    /// Whether what it changes is among what the robot only says when it is
    /// asked.
    pub const fn is_followed_by_a_question(&self) -> bool {
        matches!(self, Self::Reset(_) | Self::Quiet(_) | Self::Carpet(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn all() -> Result<Vec<Order>, Box<dyn std::error::Error>> {
        let part = |word| Part::from_word(word).ok_or("no part");
        Ok(vec![
            Order::Start,
            Order::Stop,
            Order::Pause,
            Order::Home,
            Order::Locate,
            Order::Fan("max".to_owned()),
            Order::Water("low".to_owned()),
            Order::Mode("mop".to_owned()),
            Order::Rooms {
                ids: vec!["17".to_owned(), "3".to_owned()],
                rounds: 2,
                in_order: true,
            },
            Order::Zones {
                zones: vec![Zone::new(300, 40, 100, 90)?],
                rounds: 1,
            },
            Order::GoTo { x: 5, y: -7 },
            Order::Reset(part("brush-main")?),
            Order::Reset(part("filter")?),
            Order::Carpet(true),
            Order::Carpet(false),
            Order::EmptyDock,
            Order::WashMop(true),
            Order::WashMop(false),
            Order::DryMop(true),
            Order::DryMop(false),
        ])
    }

    #[test]
    fn requests() -> TestResult {
        let requests: Vec<_> = all()?.iter().filter_map(Order::request).collect();
        let points = json!({
            "pA": {"x": 100, "y": 40}, "pB": {"x": 300, "y": 40},
            "pC": {"x": 300, "y": 90}, "pD": {"x": 100, "y": 90},
        });
        let expected = [
            ("BasicControlCapability", json!({"action": "start"})),
            ("BasicControlCapability", json!({"action": "stop"})),
            ("BasicControlCapability", json!({"action": "pause"})),
            ("BasicControlCapability", json!({"action": "home"})),
            ("LocateCapability", json!({"action": "locate"})),
            ("FanSpeedControlCapability/preset", json!({"name": "max"})),
            ("WaterUsageControlCapability/preset", json!({"name": "low"})),
            (
                "OperationModeControlCapability/preset",
                json!({"name": "mop"}),
            ),
            (
                "MapSegmentationCapability",
                json!({
                    "action": "start_segment_action", "segment_ids": ["17", "3"],
                    "iterations": 2, "customOrder": true,
                }),
            ),
            (
                "ZoneCleaningCapability",
                json!({"action": "clean", "zones": [{"points": points}], "iterations": 1}),
            ),
            (
                "GoToLocationCapability",
                json!({"action": "goto", "coordinates": {"x": 5, "y": -7}}),
            ),
            (
                "ConsumableMonitoringCapability/brush/main",
                json!({"action": "reset"}),
            ),
            (
                "ConsumableMonitoringCapability/filter",
                json!({"action": "reset"}),
            ),
            ("CarpetModeControlCapability", json!({"action": "enable"})),
            ("CarpetModeControlCapability", json!({"action": "disable"})),
            (
                "AutoEmptyDockManualTriggerCapability",
                json!({"action": "trigger"}),
            ),
            (
                "MopDockCleanManualTriggerCapability",
                json!({"action": "start"}),
            ),
            (
                "MopDockCleanManualTriggerCapability",
                json!({"action": "stop"}),
            ),
            (
                "MopDockDryManualTriggerCapability",
                json!({"action": "start"}),
            ),
            (
                "MopDockDryManualTriggerCapability",
                json!({"action": "stop"}),
            ),
        ];
        let expected = expected.map(|(path, body)| (path.to_owned(), body));
        assert_eq!(requests, expected);
        assert_eq!(Order::Quiet(ChangeOfQuiet::On(true)).request(), None);
        Ok(())
    }

    #[test]
    fn messages() -> TestResult {
        let messages: Vec<_> = all()?.iter().filter_map(Order::message).collect();
        let words: Vec<String> = messages
            .iter()
            .filter(|(_, payload)| !payload.starts_with('{'))
            .map(|(topic, payload)| format!("{topic} {payload}"))
            .collect();
        assert_eq!(
            words,
            [
                "BasicControlCapability/operation/set START",
                "BasicControlCapability/operation/set STOP",
                "BasicControlCapability/operation/set PAUSE",
                "BasicControlCapability/operation/set HOME",
                "LocateCapability/locate/set PERFORM",
                "FanSpeedControlCapability/preset/set max",
                "WaterUsageControlCapability/preset/set low",
                "OperationModeControlCapability/preset/set mop",
                "ConsumableMonitoringCapability/brush-main/reset/set PERFORM",
                "ConsumableMonitoringCapability/filter/reset/set PERFORM",
                "CarpetModeControlCapability/enabled/set ON",
                "CarpetModeControlCapability/enabled/set OFF",
                "AutoEmptyDockManualTriggerCapability/trigger/set PERFORM",
            ]
        );
        // The others are what the request says, without the action.
        let details = messages
            .iter()
            .filter(|(_, payload)| payload.starts_with('{'));
        let details =
            details.map(|(topic, payload)| Ok((&**topic, serde_json::from_str(payload)?)));
        let details: Vec<(&str, Value)> = details.collect::<Result<_, serde_json::Error>>()?;
        let places = [
            ("MapSegmentationCapability/clean/set", 8),
            ("ZoneCleaningCapability/start/set", 9),
            ("GoToLocationCapability/go/set", 10),
        ];
        let mut expected = Vec::new();
        for (topic, place) in places {
            let (_, mut body) = all()?[place].request().ok_or("no request")?;
            body.as_object_mut().ok_or("no object")?.remove("action");
            expected.push((topic, body));
        }
        assert_eq!(details, expected);
        Ok(())
    }

    #[test]
    fn one_change_of_the_quiet_time_leaves_the_rest() {
        let before = Quiet {
            is_on: false,
            from: 22 * 60,
            until: 7 * 60 + 5,
        };
        let changes = [
            ChangeOfQuiet::On(true),
            ChangeOfQuiet::From(1290),
            ChangeOfQuiet::Until(0),
        ];
        let after = changes.map(|change| quiet_as_json(change.of(before)));
        let time = |hour: u8, minute: u8| json!({"hour": hour, "minute": minute});
        let expected = [
            json!({"enabled": true, "start": time(22, 0), "end": time(7, 5)}),
            json!({"enabled": false, "start": time(21, 30), "end": time(7, 5)}),
            json!({"enabled": false, "start": time(22, 0), "end": time(0, 0)}),
        ];
        assert_eq!(after, expected);
    }
}
