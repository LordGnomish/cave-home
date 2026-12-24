// SPDX-License-Identifier: Apache-2.0
//! A valve for water or gas (`components/mqtt/valve.py`,
//! `components/valve/__init__.py`).
//!
//! It says that it is open or closed, or how far open it is
//! (`reports_position`), and never both.

use super::part::Scale;
use super::{Around, Kind, Look, NOTHING, Told, is_assumed, read, worded};
use crate::fields::{Fields, Problem};
use crate::template::{Said, Template};
use crate::wish::{AskError, Wish};
use crate::{classes, text};
use cave_home_hub::command::Valve as ValveWish;
use cave_home_hub::feature::valve::{CLOSE, OPEN, SET_POSITION, STOP};
use minijinja::Value;
use serde_json::{Map, Value as Json};

/// Names the templates can use.
const LIMITS: [&str; 2] = ["position_open", "position_closed"];
const POSITION_NAMES: [&str; 3] = ["position", "position_open", "position_closed"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Movement {
    Opening,
    Closing,
}

#[derive(Clone)]
pub struct Valve {
    class: Option<&'static str>,
    command_topic: Option<String>,
    command_template: Option<Template>,
    /// What the device is told, `None` for what it cannot do.
    open: Option<String>,
    close: Option<String>,
    stop: Option<String>,
    state_topic: Option<String>,
    template: Option<Template>,
    /// What the device says.
    says_open: String,
    says_opening: String,
    says_closed: String,
    says_closing: String,
    /// Whether it says how far open it is, and not only that.
    has_position: bool,
    scale: Scale,
    is_assumed: bool,
    is_closed: Option<bool>,
    movement: Option<Movement>,
    position: Option<u8>,
}

impl Kind for Valve {
    const OWN_ATTRIBUTES: &'static [&'static str] = &["current_position"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let has_position = fields.is("reports_position", false)?;
        // Words that such a valve never says and never hears.
        for word in [
            "payload_open",
            "payload_close",
            "state_open",
            "state_closed",
        ] {
            if has_position && fields.has(word) {
                return Err(Problem::NotTogether("reports_position", word));
            }
        }
        let state_topic = fields.heard_on("state_topic")?;
        Ok(Self {
            class: fields.one_of("device_class", &classes::VALVE)?,
            command_topic: fields.told_on("command_topic")?,
            command_template: fields.template_with("command_template", &POSITION_NAMES)?,
            open: fields.text_unless_null("payload_open", "OPEN")?,
            close: fields.text_unless_null("payload_close", "CLOSE")?,
            stop: fields.text_or_null("payload_stop")?,
            is_assumed: is_assumed(fields, state_topic.as_ref())?,
            state_topic,
            template: fields.template_with("value_template", &LIMITS)?,
            says_open: fields.text_or("state_open", "open")?,
            says_opening: fields.text_or("state_opening", "opening")?,
            says_closed: fields.text_or("state_closed", "closed")?,
            says_closing: fields.text_or("state_closing", "closing")?,
            has_position,
            scale: Scale {
                closed: fields.made_whole("position_closed", 0)?,
                open: fields.made_whole("position_open", 100)?,
            },
            is_closed: None,
            movement: None,
            position: None,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        self.state_topic.iter().map(|topic| (&**topic, 0)).collect()
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        let mut variables = around.variables();
        variables.extend(self.limits());
        let text = read(self.template.as_ref(), said, variables)?;
        if text.is_empty() {
            return None;
        }
        // It can say both in one message.
        let object: Option<Map<String, Json>> = serde_json::from_str(&text).ok();
        let state = object
            .as_ref()
            .map_or(Some(&*text), |object| object.get("state")?.as_str());
        if !self.has_position {
            return self.hear_state(state?);
        }
        match &object {
            Some(object) => {
                let position = text::json(object.get("position")?)?;
                self.hear_position(&position, state)
            }
            None => self.hear_position(&text, state),
        }
    }

    fn look(&self) -> Look {
        let is_closed = if self.has_position {
            self.position.map(|position| position == 0)
        } else {
            self.is_closed
        };
        let state = match (self.movement, is_closed) {
            (Some(Movement::Opening), _) => Some("opening"),
            (Some(Movement::Closing), _) => Some("closing"),
            (None, Some(true)) => Some("closed"),
            (None, Some(false)) => Some("open"),
            (None, None) => None,
        };
        let has_command = self.command_topic.is_some();
        let features = [
            (has_command && self.open.is_some(), OPEN),
            (has_command && self.close.is_some(), CLOSE),
            (self.has_position, SET_POSITION),
            (self.stop.is_some(), STOP),
        ]
        .into_iter()
        .filter(|(is_there, _)| *is_there)
        .fold(0, |features, (_, feature)| features | feature);
        let look = Look::new(state)
            .with("is_closed", is_closed)
            .with("supported_features", features)
            .with_some("device_class", self.class)
            .assumed(self.is_assumed);
        if self.has_position {
            look.with("current_position", self.position)
        } else {
            look
        }
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let Wish::Valve(wish) = *wish else {
            return Err(AskError::NotSupported);
        };
        let word = match wish {
            ValveWish::Open => &self.open,
            ValveWish::Close => &self.close,
            ValveWish::Stop => &self.stop,
            ValveWish::Position(_) => &None,
        };
        let topic = self.command_topic.clone().ok_or(AskError::NotSupported)?;
        let template = self.command_template.as_ref();
        let payload = if let ValveWish::Position(percent) = wish {
            if !self.has_position {
                return Err(AskError::NotSupported);
            }
            let position = ("position", percent.get().into());
            let own = self.limits().into_iter().chain([position]);
            let value = self.scale.value(percent.get()).round_ties_even();
            worded(template, text::whole(value), around, own)?
        } else {
            let word = word.as_deref().ok_or(AskError::NotSupported)?;
            worded(template, word, around, [])?
        };
        if self.is_assumed && wish != ValveWish::Stop {
            self.movement = None;
            match wish {
                ValveWish::Position(percent) => self.position = Some(percent.get()),
                _ => self.is_closed = Some(wish == ValveWish::Close),
            }
        }
        Ok(vec![(topic, payload)])
    }

    fn take_over(&mut self, before: &Self) {
        self.is_closed = before.is_closed;
        self.movement = before.movement;
        self.position = before.position;
    }
}

impl Valve {
    fn limits(&self) -> [(&'static str, Value); 2] {
        [
            (LIMITS[0], self.scale.open.into()),
            (LIMITS[1], self.scale.closed.into()),
        ]
    }

    fn movement(&self, state: &str) -> Option<Movement> {
        if state == self.says_opening {
            Some(Movement::Opening)
        } else if state == self.says_closing {
            Some(Movement::Closing)
        } else {
            None
        }
    }

    fn hear_state(&mut self, state: &str) -> Option<()> {
        let movement = self.movement(state);
        self.is_closed = if movement.is_some() || state == self.says_open {
            Some(false)
        } else if state == self.says_closed {
            Some(true)
        } else if state == NOTHING {
            None
        } else {
            return None;
        };
        self.movement = movement;
        Some(())
    }

    /// A message with a position, or with a state, or with both. Where there is
    /// no more than one word, it is both.
    fn hear_position(&mut self, position: &str, state: Option<&str>) -> Option<()> {
        let movement = state.and_then(|state| self.movement(state));
        if movement.is_none() && state == Some(NOTHING) {
            self.position = None;
            return Some(());
        }
        let number = text::read_float(position).filter(|number| number.is_finite());
        let percent = number.and_then(|number| self.scale.percent(number));
        if let Some(percent) = percent.map(|percent| percent.clamp(0.0, 100.0)) {
            self.position = text::whole(percent).and_then(|percent| u8::try_from(percent).ok());
            // It has got to where it can go no further.
            if percent <= 0.0 || percent >= 100.0 {
                self.movement = None;
            }
        }
        if movement.is_some() {
            self.movement = movement;
        }
        (percent.is_some() || movement.is_some()).then_some(())
    }
}
