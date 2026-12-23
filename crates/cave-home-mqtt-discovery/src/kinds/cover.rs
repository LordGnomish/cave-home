// SPDX-License-Identifier: Apache-2.0
//! A cover: a blind, a shutter, a garage door (`components/mqtt/cover.py`,
//! `components/cover/__init__.py`).

use super::{Around, Kind, Look, NOTHING, Told, heard, read, worded};
use crate::classes;
use crate::fields::{Fields, Problem};
use crate::template::{Said, Template, Variables};
use crate::text;
use crate::wish::{AskError, Wish};
use minijinja::Value;
use serde_json::Value as Json;

/// What a cover can be asked for.
const OPEN: u32 = 1;
const CLOSE: u32 = 2;
const SET_POSITION: u32 = 4;
const STOP: u32 = 8;
/// To open, to close, to stop the tilt, and to set it.
const TILT: u32 = 16 + 32 + 64 + 128;

/// The numbers of the parts, in the order in which they are heard.
const POSITION: u8 = 0;
const STATE: u8 = 1;
const TILTED: u8 = 2;

/// Names the templates for a position can use.
const LIMITS: [&str; 4] = ["position_open", "position_closed", "tilt_min", "tilt_max"];
const POSITION_NAMES: [&str; 5] = [
    "position",
    "position_open",
    "position_closed",
    "tilt_min",
    "tilt_max",
];
const TILT_NAMES: [&str; 5] = [
    "tilt_position",
    "position_open",
    "position_closed",
    "tilt_min",
    "tilt_max",
];

/// A scale of a device: which of its numbers is closed and which is open.
#[derive(Clone, Copy)]
struct Scale {
    closed: i32,
    open: i32,
}

impl Scale {
    /// How many numbers there are, or `None` if there is no scale.
    fn length(self) -> Option<f64> {
        let length = f64::from(self.open) - f64::from(self.closed);
        (length != 0.0).then_some(length)
    }

    /// `value` in percent (`ranged_value_to_percentage`).
    fn percent(self, value: f64) -> Option<f64> {
        let share = (value - f64::from(self.closed)) * 100.0 / self.length()?;
        Some(share.floor())
    }

    /// The number of the device for `percent` (`percentage_to_ranged_value`).
    fn value(self, percent: u8) -> f64 {
        let length = self.length().unwrap_or(0.0);
        let value = f64::from(percent) * length / 100.0 + f64::from(self.closed);
        value.round_ties_even()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Movement {
    Opening,
    Closing,
}

#[derive(Clone)]
pub struct Cover {
    class: Option<&'static str>,
    features: u32,
    command_topic: Option<String>,
    /// What the device is told, `None` for what it cannot do.
    open: Option<String>,
    close: Option<String>,
    stop: Option<String>,
    stop_tilt: Option<String>,
    state_topic: Option<String>,
    template: Option<Template>,
    /// What the device says.
    says_open: String,
    says_opening: String,
    says_closed: String,
    says_closing: String,
    says_stopped: String,
    position_topic: Option<String>,
    position_template: Option<Template>,
    set_position_topic: Option<String>,
    set_position_template: Option<Template>,
    scale: Scale,
    tilt_topic: Option<String>,
    tilt_template: Option<Template>,
    tilt_command_topic: Option<String>,
    tilt_command_template: Option<Template>,
    tilt_scale: Scale,
    /// The numbers of the device for a tilt that is open and closed.
    tilt_open: i32,
    tilt_closed: i32,
    is_assumed: bool,
    is_tilt_assumed: bool,
    /// Whether the home is to assume the tilt whatever the device says.
    is_tilt_always_assumed: bool,
    is_closed: Option<bool>,
    movement: Option<Movement>,
    position: Option<u8>,
    tilt: Option<i32>,
    /// Where it moved last.
    last: Movement,
}

impl Kind for Cover {
    const OWN_ATTRIBUTES: &'static [&'static str] = &["current_position", "current_tilt_position"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        for (field, topic) in [
            ("set_position_topic", "position_topic"),
            ("value_template", "state_topic"),
            ("position_template", "position_topic"),
            ("set_position_template", "set_position_topic"),
            ("tilt_command_template", "tilt_command_topic"),
            ("tilt_status_template", "tilt_status_topic"),
        ] {
            if fields.has(field) && !fields.has(topic) {
                return Err(Problem::Missing(topic));
            }
        }
        let command_topic = fields.told_on("command_topic")?;
        let state_topic = fields.heard_on("state_topic")?;
        let position_topic = fields.heard_on("position_topic")?;
        let set_position_topic = fields.told_on("set_position_topic")?;
        let tilt_topic = fields.heard_on("tilt_status_topic")?;
        let tilt_command_topic = fields.told_on("tilt_command_topic")?;
        let open = fields.text_unless_null("payload_open", "OPEN")?;
        let close = fields.text_unless_null("payload_close", "CLOSE")?;
        let stop = fields.text_unless_null("payload_stop", "STOP")?;
        let mut features = 0;
        let has_command = command_topic.is_some();
        for (is_there, feature) in [
            (has_command && open.is_some(), OPEN),
            (has_command && close.is_some(), CLOSE),
            (has_command && stop.is_some(), STOP),
            (set_position_topic.is_some(), SET_POSITION),
            (tilt_command_topic.is_some(), TILT),
        ] {
            if is_there {
                features |= feature;
            }
        }
        let tilt_scale = Scale {
            closed: fields.whole("tilt_min", 0)?,
            open: fields.whole("tilt_max", 100)?,
        };
        if tilt_scale.length().is_none() {
            return Err(Problem::NotTogether("tilt_min", "tilt_max"));
        }
        // Nothing it could say anything on.
        let is_mute = position_topic.is_none() && state_topic.is_none() && tilt_topic.is_none();
        let is_tilt_always_assumed = fields.is("tilt_optimistic", false)?;
        Ok(Self {
            class: fields.one_of("device_class", &classes::COVER)?,
            features,
            open,
            close,
            stop,
            stop_tilt: fields.text_unless_null("payload_stop_tilt", "STOP")?,
            template: fields.template("value_template")?,
            says_open: fields.text_or("state_open", "open")?,
            says_opening: fields.text_or("state_opening", "opening")?,
            says_closed: fields.text_or("state_closed", "closed")?,
            says_closing: fields.text_or("state_closing", "closing")?,
            says_stopped: fields.text_or("state_stopped", "stopped")?,
            position_template: fields.template_with("position_template", &LIMITS)?,
            set_position_template: fields
                .template_with("set_position_template", &POSITION_NAMES)?,
            scale: Scale {
                closed: fields.whole("position_closed", 0)?,
                open: fields.whole("position_open", 100)?,
            },
            tilt_template: fields.template_with("tilt_status_template", &LIMITS)?,
            tilt_command_template: fields.template_with("tilt_command_template", &TILT_NAMES)?,
            tilt_scale,
            tilt_open: fields.whole("tilt_opened_value", 100)?,
            tilt_closed: fields.whole("tilt_closed_value", 0)?,
            is_assumed: fields.is("optimistic", false)? || is_mute,
            is_tilt_assumed: is_tilt_always_assumed || tilt_topic.is_none(),
            is_tilt_always_assumed,
            command_topic,
            state_topic,
            position_topic,
            set_position_topic,
            tilt_topic,
            tilt_command_topic,
            is_closed: None,
            movement: None,
            position: None,
            tilt: None,
            last: Movement::Opening,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        [
            (&self.position_topic, POSITION),
            (&self.state_topic, STATE),
            (&self.tilt_topic, TILTED),
        ]
        .into_iter()
        .filter_map(|(topic, part)| Some((topic.as_deref()?, part)))
        .collect()
    }

    fn hear(&mut self, part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        match part {
            STATE => {
                let text = heard(self.template.as_ref(), said, around)?;
                self.hear_state(&text)
            }
            POSITION => {
                let text = read(self.position_template.as_ref(), said, self.limits(around))?;
                self.hear_position(&text)
            }
            _ => {
                let text = read(self.tilt_template.as_ref(), said, self.limits(around))?;
                self.hear_tilt(text::read_float(&text)?)
            }
        }
    }

    fn look(&self) -> Look {
        let state = match (self.movement, self.is_closed) {
            (Some(Movement::Opening), _) => Some("opening"),
            (Some(Movement::Closing), _) => Some("closing"),
            (None, Some(true)) => Some("closed"),
            (None, Some(false)) => Some("open"),
            (None, None) => None,
        };
        Look::new(state)
            .with("is_closed", self.is_closed)
            .with("supported_features", self.features)
            .with_some("device_class", self.class)
            .with_some("current_position", self.position)
            .with_some("current_tilt_position", self.tilt)
            .assumed(self.is_assumed)
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let told = match wish {
            Wish::Open => self.tell(self.open.as_ref(), OPEN)?,
            Wish::Close => self.tell(self.close.as_ref(), CLOSE)?,
            Wish::Stop => self.tell(self.stop.as_ref(), STOP)?,
            Wish::Toggle => {
                let wish = self.toggled();
                return self.ask(&wish, around);
            }
            Wish::Position(percent) => self.tell_position(*percent, around)?,
            Wish::OpenTilt => self.tell_tilt(self.tilt_open, self.tilt_open, around)?,
            Wish::CloseTilt => self.tell_tilt(self.tilt_closed, self.tilt_closed, around)?,
            Wish::TiltPosition(percent) => {
                let value = text::whole(self.tilt_scale.value(*percent));
                let value = value.and_then(|value| i32::try_from(value).ok());
                let value = value.unwrap_or(self.tilt_closed);
                self.tell_tilt((*percent).into(), value, around)?
            }
            Wish::ToggleTilt => {
                let is_closed = self
                    .tilt
                    .zip(self.tilt_percent(self.tilt_closed))
                    .is_some_and(|(tilt, closed)| tilt <= closed);
                let wish = if is_closed {
                    Wish::OpenTilt
                } else {
                    Wish::CloseTilt
                };
                return self.ask(&wish, around);
            }
            Wish::StopTilt => {
                let topic = self
                    .tilt_command_topic
                    .clone()
                    .ok_or(AskError::NotSupported)?;
                let word = self.stop_tilt.clone().ok_or(AskError::NotSupported)?;
                (topic, word)
            }
            _ => return Err(AskError::NotSupported),
        };
        self.assume(wish);
        Ok(vec![told])
    }

    fn take_over(&mut self, before: &Self) {
        self.is_closed = before.is_closed;
        self.movement = before.movement;
        self.position = before.position;
        self.tilt = before.tilt;
        self.last = before.last;
    }
}

impl Cover {
    /// The names and values the templates for a position can use.
    fn limits(&self, around: &Around<'_>) -> Variables {
        let mut variables = around.variables();
        variables.extend(self.limit_values());
        variables
    }

    fn limit_values(&self) -> [(&'static str, Value); 4] {
        [
            ("position_open", self.scale.open.into()),
            ("position_closed", self.scale.closed.into()),
            ("tilt_min", self.tilt_scale.closed.into()),
            ("tilt_max", self.tilt_scale.open.into()),
        ]
    }

    fn hear_state(&mut self, text: &str) -> Option<()> {
        let (is_closed, movement) = match text {
            "" => return None,
            text if text == self.says_stopped => {
                let is_closed = if self.position_topic.is_some() {
                    self.position == Some(0)
                } else {
                    // It was closing, or it was closed.
                    self.movement == Some(Movement::Closing)
                        || (self.movement.is_none() && self.is_closed == Some(true))
                };
                (Some(is_closed), None)
            }
            text if text == self.says_opening => (Some(false), Some(Movement::Opening)),
            text if text == self.says_closing => (Some(false), Some(Movement::Closing)),
            text if text == self.says_open => (Some(false), None),
            text if text == self.says_closed => (Some(true), None),
            NOTHING => (None, None),
            _ => return None,
        };
        self.is_closed = is_closed;
        self.movement = movement;
        if let Some(movement) = movement {
            self.last = movement;
        }
        Some(())
    }

    fn hear_position(&mut self, text: &str) -> Option<()> {
        let json = serde_json::from_str::<Json>(text).ok();
        let position = match json.as_ref().and_then(Json::as_object) {
            Some(both) if !both.is_empty() => {
                let number = |value: &Json| match value {
                    Json::String(text) => text::read_float(text),
                    value => value.as_f64(),
                };
                let position = both.get("position")?;
                if let Some(tilt) = both.get("tilt_position") {
                    if !self.is_tilt_always_assumed {
                        self.is_tilt_assumed = false;
                    }
                    let _ = number(tilt).and_then(|tilt| self.hear_tilt(tilt));
                }
                number(position)
            }
            _ => text::read_float(text),
        };
        let percent = self
            .scale
            .percent(position.filter(|value| value.is_finite())?)?;
        let percent = u8::try_from(text::whole(percent.clamp(0.0, 100.0))?).ok()?;
        self.position = Some(percent);
        if self.state_topic.is_none() {
            self.is_closed = Some(percent == 0);
            self.movement = None;
        }
        Some(())
    }

    fn hear_tilt(&mut self, tilt: f64) -> Option<()> {
        let tilt = tilt.round_ties_even();
        let (one, other) = (self.tilt_scale.closed, self.tilt_scale.open);
        let limits = f64::from(one.min(other))..=f64::from(one.max(other));
        if !limits.contains(&tilt) {
            return None;
        }
        let percent = self.tilt_scale.percent(tilt)?;
        self.tilt = i32::try_from(text::whole(percent)?).ok();
        Some(())
    }

    fn tilt_percent(&self, value: i32) -> Option<i32> {
        let percent = self.tilt_scale.percent(value.into())?;
        i32::try_from(text::whole(percent)?).ok()
    }

    fn tell(&self, word: Option<&String>, feature: u32) -> Result<Told, AskError> {
        let is_there = self.features & feature != 0;
        let told = self.command_topic.clone().zip(word.cloned());
        told.filter(|_| is_there).ok_or(AskError::NotSupported)
    }

    /// What to do when it is to be toggled (`_get_toggle_function`).
    fn toggled(&self) -> Wish {
        let is_closing = self.movement == Some(Movement::Closing);
        if self.movement.is_some() && self.features & STOP != 0 {
            Wish::Stop
        } else if self.is_closed == Some(true) || is_closing {
            Wish::Open
        } else if self.position == Some(100)
            || self.movement.is_some()
            || self.last == Movement::Opening
        {
            Wish::Close
        } else {
            Wish::Open
        }
    }

    fn tell_position(&self, percent: u8, around: &Around<'_>) -> Result<Told, AskError> {
        let topic = self
            .set_position_topic
            .clone()
            .ok_or(AskError::NotSupported)?;
        let value = text::whole(self.scale.value(percent)).unwrap_or(0);
        let own = self
            .limit_values()
            .into_iter()
            .chain([("position", percent.into())]);
        let template = self.set_position_template.as_ref();
        Ok((topic, worded(template, value, around, own)?))
    }

    /// Tell it the tilt `value`, which its template knows as `position`.
    fn tell_tilt(&self, position: i32, value: i32, around: &Around<'_>) -> Result<Told, AskError> {
        let topic = self
            .tilt_command_topic
            .clone()
            .ok_or(AskError::NotSupported)?;
        let own = self
            .limit_values()
            .into_iter()
            .chain([("tilt_position", position.into())]);
        let template = self.tilt_command_template.as_ref();
        Ok((topic, worded(template, value, around, own)?))
    }

    /// Be as `wish` says, where the device does not say how it is.
    fn assume(&mut self, wish: &Wish) {
        if self.is_tilt_assumed {
            match wish {
                Wish::OpenTilt => self.tilt = self.tilt_percent(self.tilt_open),
                Wish::CloseTilt => self.tilt = self.tilt_percent(self.tilt_closed),
                Wish::TiltPosition(percent) => self.tilt = Some((*percent).into()),
                _ => {}
            }
        }
        if !self.is_assumed {
            return;
        }
        let (is_closed, position) = match wish {
            Wish::Open => (false, self.position_topic.as_ref().map(|_| 100)),
            Wish::Close => (true, self.position_topic.as_ref().map(|_| 0)),
            Wish::Position(percent) => {
                let is_closed = i32::from(*percent) <= self.scale.closed;
                (is_closed, Some(*percent))
            }
            _ => return,
        };
        self.is_closed = Some(is_closed);
        self.movement = None;
        self.position = position.or(self.position);
    }
}
