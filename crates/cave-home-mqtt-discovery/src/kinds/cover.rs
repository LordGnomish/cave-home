// SPDX-License-Identifier: Apache-2.0
//! A cover: a blind, a shutter, a garage door (`components/mqtt/cover.py`,
//! `components/cover/__init__.py`).

use super::part::Scale;
use super::{Around, Kind, Look, NOTHING, Told, heard, read, worded};
use crate::classes;
use crate::fields::{Fields, Problem};
use crate::template::{Said, Template, Variables};
use crate::text;
use crate::wish::{AskError, Wish};
use minijinja::Value;
use serde_json::Value as Json;
use std::cmp::Ordering;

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Movement {
    Opening,
    Closing,
}

/// The fields that say where the slats let the most light in and where none,
/// in percent, and at which angles they are at both ends.
const PLACES: [&str; 4] = [
    "tilt_start_angle",
    "tilt_end_angle",
    "open_tilt_position",
    "closed_tilt_positions",
];
/// The same in the numbers of the device, as it was before.
const VALUES: [&str; 2] = ["tilt_opened_value", "tilt_closed_value"];

/// Where the slats are open and where they are closed, in percent. Those that
/// are flat halfway are closed at both ends.
#[derive(Clone)]
struct Slats {
    open: u8,
    closed: Vec<u8>,
    /// The angles at 0 and at 100 percent; flat is 0 degrees.
    angles: Option<(i32, i32)>,
}

impl Slats {
    /// `None` if the device does not say it in these words.
    fn read(fields: Fields<'_>) -> Result<Option<Self>, Problem> {
        let Some(place) = PLACES.into_iter().find(|name| fields.has(name)) else {
            return Ok(None);
        };
        if let Some(value) = VALUES.into_iter().find(|name| fields.has(name)) {
            return Err(Problem::NotTogether(place, value));
        }
        let start = fields.whole_in("tilt_start_angle", -90..=90)?;
        let end = fields.whole_in("tilt_end_angle", -90..=90)?;
        if start == end && start.is_some() || start.is_some() != end.is_some() {
            return Err(Problem::NotTogether("tilt_start_angle", "tilt_end_angle"));
        }
        let angles = start.zip(end);
        let open = fields.whole_in("open_tilt_position", 0..=100)?;
        let open = open.and_then(|open| u8::try_from(open).ok());
        let open = open.unwrap_or_else(|| angles.map_or(100, |angles| flat(angles).unwrap_or(100)));
        let closed = match fields.list("closed_tilt_positions") {
            Some(given) => closed(&given).ok_or(Problem::Value("closed_tilt_positions"))?,
            None => match angles {
                Some((start, end)) => match start.abs().cmp(&end.abs()) {
                    Ordering::Equal => vec![0, 100],
                    Ordering::Greater => vec![0],
                    Ordering::Less => vec![100],
                },
                None => other_end(open),
            },
        };
        if closed.contains(&open) {
            return Err(Problem::NotTogether(
                "open_tilt_position",
                "closed_tilt_positions",
            ));
        }
        Ok(Some(Self {
            open,
            closed,
            angles,
        }))
    }

    /// The same from the numbers `open` and `closed` of the device, in percent.
    fn from_values(open: Option<i32>, closed: Option<i32>) -> Self {
        let percent = |value: Option<i32>| u8::try_from(value?.clamp(0, 100)).ok();
        let open = percent(open).unwrap_or(100);
        let closed = percent(closed).unwrap_or(0);
        let ends = if [0, 100].contains(&closed) {
            vec![closed]
        } else {
            other_end(open)
        };
        let (open, closed) = if ends.contains(&open) {
            (100, vec![0])
        } else {
            (open, ends)
        };
        Self {
            open,
            closed,
            angles: None,
        }
    }

    /// Where they are closed next when they are at `tilt`.
    fn nearest_closed(&self, tilt: Option<i32>) -> u8 {
        match (&*self.closed, self.angles) {
            (&[one], _) => one,
            (_, Some((start, end))) if start.abs() > end.abs() => 0,
            (_, Some((start, end))) if start.abs() < end.abs() => 100,
            _ if tilt.is_some_and(|tilt| tilt > 50) => 100,
            _ => 0,
        }
    }
}

/// Where slats with these angles at the ends are flat, or as flat as they get.
fn flat((start, end): (i32, i32)) -> Option<u8> {
    let place = f64::from(-start) * 100.0 / f64::from(end - start);
    u8::try_from(text::whole(place.round_ties_even().clamp(0.0, 100.0))?).ok()
}

/// The ends in `given`, each once.
fn closed(given: &[&Json]) -> Option<Vec<u8>> {
    let ends = given.iter().map(|end| match end.as_i64() {
        Some(0) => Some(0),
        Some(100) => Some(100),
        _ => None,
    });
    let mut ends: Vec<u8> = ends.collect::<Option<_>>()?;
    let count = ends.len();
    ends.sort_unstable();
    ends.dedup();
    (count > 0 && count == ends.len()).then_some(ends)
}

/// Where slats are closed that are open at `open` and do not say more.
fn other_end(open: u8) -> Vec<u8> {
    vec![if open == 0 { 100 } else { 0 }]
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
    slats: Slats,
    /// The numbers of the device for a tilt that is open and closed, `None` if
    /// it says that in percent.
    tilt_values: Option<(i32, i32)>,
    is_assumed: bool,
    is_tilt_assumed: bool,
    /// Whether the home is to assume the tilt whatever the device says.
    is_tilt_always_assumed: bool,
    is_closed: Option<bool>,
    movement: Option<Movement>,
    position: Option<u8>,
    tilt: Option<i32>,
}

impl Kind for Cover {
    const OWN_ATTRIBUTES: &'static [&'static str] = &[
        "closed_tilt_positions",
        "current_position",
        "current_tilt_position",
        "open_tilt_position",
        "tilt_end_angle",
        "tilt_start_angle",
    ];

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
        let [open_value, closed_value] = VALUES;
        let open_value = fields.whole(open_value, 100)?;
        let closed_value = fields.whole(closed_value, 0)?;
        let given = Slats::read(fields)?;
        let tilt_values = given.is_none().then_some((open_value, closed_value));
        let slats = given.unwrap_or_else(|| {
            let percent = |value| tilt_percent(tilt_scale, value);
            Slats::from_values(percent(open_value), percent(closed_value))
        });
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
            slats,
            tilt_values,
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
        let look = Look::new(state)
            .with("is_closed", self.is_closed)
            .with("supported_features", self.features)
            .with_some("device_class", self.class)
            .with_some("current_position", self.position)
            .with_some("current_tilt_position", self.tilt)
            .assumed(self.is_assumed);
        if self.features & TILT == 0 {
            return look;
        }
        let Slats {
            open,
            closed,
            angles,
        } = &self.slats;
        look.with("open_tilt_position", *open)
            .with("closed_tilt_positions", closed.clone())
            .with_some("tilt_start_angle", angles.map(|(start, _)| start))
            .with_some("tilt_end_angle", angles.map(|(_, end)| end))
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        let place = match wish {
            Wish::OpenTilt => Some(self.slats.open),
            Wish::CloseTilt => Some(self.slats.nearest_closed(self.tilt)),
            _ => None,
        };
        let place = place.filter(|_| self.tilt_values.is_none());
        let place = place.map(Wish::TiltPosition);
        let wish = place.as_ref().unwrap_or(wish);
        let (tilt_open, tilt_closed) = self.tilt_values.unwrap_or((100, 0));
        let told = match wish {
            Wish::Open => self.tell(self.open.as_ref(), OPEN)?,
            Wish::Close => self.tell(self.close.as_ref(), CLOSE)?,
            Wish::Stop => self.tell(self.stop.as_ref(), STOP)?,
            Wish::Position(percent) => self.tell_position(*percent, around)?,
            Wish::OpenTilt => self.tell_tilt(tilt_open, tilt_open, around)?,
            Wish::CloseTilt => self.tell_tilt(tilt_closed, tilt_closed, around)?,
            Wish::TiltPosition(percent) => {
                let value = text::whole(self.tilt_scale.value(*percent).round_ties_even());
                let value = value.and_then(|value| i32::try_from(value).ok());
                let value = value.unwrap_or(tilt_closed);
                self.tell_tilt((*percent).into(), value, around)?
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
    }
}

impl Cover {
    /// Whether it lets in nothing but light. One that does not say what it is can
    /// be a gate.
    pub fn is_a_blind(&self) -> bool {
        let class = self.class.unwrap_or_default();
        ["blind", "curtain", "shade", "shutter"].contains(&class)
    }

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

    fn tell(&self, word: Option<&String>, feature: u32) -> Result<Told, AskError> {
        let is_there = self.features & feature != 0;
        let told = self.command_topic.clone().zip(word.cloned());
        told.filter(|_| is_there).ok_or(AskError::NotSupported)
    }

    fn tell_position(&self, percent: u8, around: &Around<'_>) -> Result<Told, AskError> {
        let topic = self
            .set_position_topic
            .clone()
            .ok_or(AskError::NotSupported)?;
        let value = text::whole(self.scale.value(percent).round_ties_even()).unwrap_or(0);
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
            let percent = |value: fn((i32, i32)) -> i32| {
                tilt_percent(self.tilt_scale, value(self.tilt_values?))
            };
            match wish {
                Wish::OpenTilt => self.tilt = percent(|(open, _)| open),
                Wish::CloseTilt => self.tilt = percent(|(_, closed)| closed),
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

/// The number `value` of the device for a tilt in percent.
fn tilt_percent(scale: Scale, value: i32) -> Option<i32> {
    i32::try_from(text::whole(scale.percent(value.into())?)?).ok()
}
