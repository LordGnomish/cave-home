// SPDX-License-Identifier: Apache-2.0
//! A vacuum cleaner (`components/mqtt/vacuum.py`,
//! `components/vacuum/__init__.py`).

use super::{Around, Kind, LONGEST, Look, Told};
use crate::fields::{Fields, Problem};
use crate::template::Said;
use crate::wish::{AskError, Wish};
use cave_home_hub::command::Vacuum as VacuumWish;
use cave_home_hub::feature::vacuum::{
    CLEAN_SPOT, FAN_SPEED, LOCATE, PAUSE, RETURN_HOME, START, STOP,
};
use serde_json::{Value as Json, json};

/// What Home Assistant has besides, and this home does not ask for.
const STATUS: u32 = 128;
const SEND_COMMAND: u32 = 256;
/// Every one of them says what it does.
const STATES: u32 = 4096;

/// The functions by the names a device gives them.
const FUNCTIONS: [(&str, u32); 9] = [
    ("start", START),
    ("pause", PAUSE),
    ("stop", STOP),
    ("return_home", RETURN_HOME),
    ("fan_speed", FAN_SPEED),
    ("status", STATUS),
    ("send_command", SEND_COMMAND),
    ("locate", LOCATE),
    ("clean_spot", CLEAN_SPOT),
];

/// What it does.
const KNOWN_STATES: [&str; 6] = ["cleaning", "docked", "error", "idle", "paused", "returning"];

/// What it is told: the field with the word, and the word if there is none.
const COMMANDS: [(VacuumWish, &str, &str); 6] = [
    (VacuumWish::Start, "payload_start", "start"),
    (VacuumWish::Pause, "payload_pause", "pause"),
    (VacuumWish::Stop, "payload_stop", "stop"),
    (
        VacuumWish::ReturnToBase,
        "payload_return_to_base",
        "return_to_base",
    ),
    (VacuumWish::CleanSpot, "payload_clean_spot", "clean_spot"),
    (VacuumWish::Locate, "payload_locate", "locate"),
];

#[derive(Clone)]
pub struct Vacuum {
    features: u32,
    speeds: Vec<String>,
    command_topic: Option<String>,
    speed_topic: Option<String>,
    /// The word for each of [`COMMANDS`].
    words: [String; 6],
    state_topic: Option<String>,
    state: Option<&'static str>,
    /// As the device has written it.
    speed: Json,
}

impl Kind for Vacuum {
    const OWN_ATTRIBUTES: &'static [&'static str] = &["fan_speed"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let mut features = STATES;
        match fields.texts("supported_features")? {
            None => features |= START | STOP | RETURN_HOME | CLEAN_SPOT,
            Some(names) => {
                for name in names {
                    let mut known = FUNCTIONS.iter();
                    let known = known.find(|(known, _)| *known == name);
                    features |= known.ok_or(Problem::Value("supported_features"))?.1;
                }
            }
        }
        let rooms = fields.told_on("clean_segments_command_topic")?;
        if rooms.is_some() && !fields.has("unique_id") {
            return Err(Problem::Missing("unique_id"));
        }
        let mut words: [String; 6] = Default::default();
        for (word, (_, field, default)) in words.iter_mut().zip(COMMANDS) {
            *word = fields.text_or(field, default)?;
        }
        Ok(Self {
            features,
            speeds: fields.texts("fan_speed_list")?.unwrap_or_default(),
            command_topic: fields.told_on("command_topic")?,
            speed_topic: fields.told_on("set_fan_speed_topic")?,
            words,
            // Home Assistant allows no wildcard here.
            state_topic: fields.told_on("state_topic")?,
            state: None,
            speed: Json::Null,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        self.state_topic.iter().map(|topic| (&**topic, 0)).collect()
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, _around: &Around<'_>) -> Option<()> {
        let object = said.json()?.as_object()?;
        match object.get("state") {
            Some(Json::Null) => self.state = None,
            Some(Json::String(word)) => {
                let mut known = KNOWN_STATES.into_iter();
                self.state = known.find(|known| known == word).or(self.state);
            }
            _ => {}
        }
        // A word or a number, and not a longer word than any other.
        let is_short = |speed: &&Json| match speed {
            Json::String(word) => word.len() <= LONGEST,
            Json::Array(_) | Json::Object(_) => false,
            _ => true,
        };
        if let Some(speed) = object.get("fan_speed").filter(is_short) {
            self.speed = speed.clone();
        } else if self.speed.is_null() {
            self.speed = json!(0);
        }
        Some(())
    }

    fn look(&self) -> Look {
        let look = Look::new(self.state).with("supported_features", self.features);
        if self.features & FAN_SPEED == 0 {
            return look;
        }
        look.with("fan_speed_list", self.speeds.clone())
            .with("fan_speed", self.speed.clone())
    }

    fn ask(&mut self, wish: &Wish, _around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::Vacuum(wish) = wish else {
            return Err(AskError::NotSupported);
        };
        let (topic, word) = if let VacuumWish::FanSpeed(speed) = wish {
            if self.speed_topic.is_some() && !self.speeds.contains(speed) {
                return Err(AskError::Value);
            }
            (&self.speed_topic, speed)
        } else {
            let mut commands = COMMANDS.iter().zip(&self.words);
            let command = commands.find(|((command, _, _), _)| command == wish);
            (
                &self.command_topic,
                command.ok_or(AskError::NotSupported)?.1,
            )
        };
        let topic = topic.clone().ok_or(AskError::NotSupported)?;
        Ok(vec![(topic, word.clone())])
    }

    fn take_over(&mut self, before: &Self) {
        self.state = before.state;
        self.speed.clone_from(&before.speed);
    }
}
