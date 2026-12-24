// SPDX-License-Identifier: Apache-2.0
//! A robot that mows the lawn (`components/mqtt/lawn_mower.py`,
//! `components/lawn_mower/const.py`).

use super::{Around, Kind, Look, Told, heard, is_assumed, worded};
use crate::fields::{Fields, Problem};
use crate::template::{Said, Template};
use crate::wish::{AskError, Wish};
use cave_home_hub::command::LawnMower as MowerWish;
use cave_home_hub::feature::lawn_mower::{DOCK, PAUSE, START_MOWING, STOP};

/// What it does.
const STATES: [&str; 6] = ["mowing", "docked", "paused", "returning", "error", "idle"];

/// What it is told: the word, the fields with the topic and the template, the
/// function, and what it does then.
const COMMANDS: [(MowerWish, &str, [&str; 2], u32, &str); 4] = [
    (
        MowerWish::Start,
        "start_mowing",
        [
            "start_mowing_command_topic",
            "start_mowing_command_template",
        ],
        START_MOWING,
        "mowing",
    ),
    (
        MowerWish::Pause,
        "pause",
        ["pause_command_topic", "pause_command_template"],
        PAUSE,
        "paused",
    ),
    (
        MowerWish::Stop,
        "stop",
        ["stop_command_topic", "stop_command_template"],
        STOP,
        "idle",
    ),
    (
        MowerWish::Dock,
        "dock",
        ["dock_command_topic", "dock_command_template"],
        DOCK,
        "docked",
    ),
];

#[derive(Clone)]
pub struct LawnMower {
    state_topic: Option<String>,
    template: Option<Template>,
    /// Where it is told each of [`COMMANDS`], and how.
    commands: [(Option<String>, Option<Template>); 4],
    is_assumed: bool,
    state: Option<&'static str>,
}

impl Kind for LawnMower {
    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let mut commands: [(Option<String>, Option<Template>); 4] = Default::default();
        for (command, (_, _, [topic, template], _, _)) in commands.iter_mut().zip(COMMANDS) {
            *command = (fields.told_on(topic)?, fields.template(template)?);
        }
        let state_topic = fields.heard_on("activity_state_topic")?;
        Ok(Self {
            template: fields.template("activity_value_template")?,
            commands,
            is_assumed: is_assumed(fields, state_topic.as_ref())?,
            state_topic,
            state: None,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        self.state_topic.iter().map(|topic| (&**topic, 0)).collect()
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let word = heard(self.template.as_ref(), said, around)?;
        self.state = if word.eq_ignore_ascii_case("none") {
            None
        } else {
            Some(STATES.into_iter().find(|known| *known == word)?)
        };
        Some(())
    }

    fn look(&self) -> Look {
        let can = COMMANDS.iter().zip(&self.commands);
        let can = can.filter(|(_, (topic, _))| topic.is_some());
        let features: u32 = can.map(|((_, _, _, feature, _), _)| feature).sum();
        Look::new(self.state)
            .with("supported_features", features)
            .assumed(self.is_assumed)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::LawnMower(wish) = wish else {
            return Err(AskError::NotSupported);
        };
        let mut commands = COMMANDS.iter().zip(&self.commands);
        let command = commands.find(|((command, ..), _)| command == wish);
        let ((_, word, _, _, then), (topic, template)) = command.ok_or(AskError::NotSupported)?;
        let topic = topic.clone().ok_or(AskError::NotSupported)?;
        let payload = worded(template.as_ref(), *word, around, [])?;
        if self.is_assumed {
            self.state = Some(then);
        }
        Ok(vec![(topic, payload)])
    }

    fn take_over(&mut self, before: &Self) {
        self.state = before.state;
    }
}
