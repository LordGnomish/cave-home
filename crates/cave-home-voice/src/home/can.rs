// SPDX-License-Identifier: Apache-2.0
//! What a thing can do of what somebody wants, and what it knows of what
//! somebody asks.

use super::sentences::{Act, Question};
use super::{Call, Thing};
use cave_home_hub::feature::{climate, cover, fan, lock, media_player};
use serde_json::{Map, Value, json};

/// What people come in by, of the classes of a cover. The page asks for the same
/// ones (`asks_first` of cave-home-portal).
const ENTRANCES: [&str; 3] = ["door", "garage", "gate"];

/// How much brighter "brighter" is, in percent.
const BRIGHTER: i64 = 20;

/// How much warmer "warmer" is, in °C.
const WARMER: f64 = 1.0;

/// What a thing is to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub service: &'static str,
    pub data: Map<String, Value>,
    /// Somebody could come in then, or a heavy door would move above them.
    pub opens_entrance: bool,
}

impl Task {
    /// For the thing with `entity_id`, which is one of `domain`.
    pub fn call(&self, domain: &str, entity_id: &str) -> Call {
        Call {
            domain: domain.to_owned(),
            service: self.service.to_owned(),
            entities: vec![entity_id.to_owned()],
            data: self.data.clone(),
        }
    }
}

fn plain(service: &'static str) -> Task {
    with(service, [])
}

fn with<const N: usize>(service: &'static str, data: [(&str, Value); N]) -> Task {
    Task {
        service,
        data: data
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
        opens_entrance: false,
    }
}

/// How `thing` does `act`, with the number that has been said. `None` if it
/// cannot.
pub fn can(thing: &Thing, act: Act, level: Option<f64>) -> Option<Task> {
    let task = of_kind(thing, act, level)?;
    // What says itself what it is, a cover with a class, has been looked at.
    let is_said = thing.domain == "cover" && thing.text("device_class").is_some();
    let starts = match act {
        Act::On | Act::Open | Act::Up | Act::Out => true,
        Act::Level => level.is_some_and(|level| level > 0.0),
        _ => false,
    };
    Some(if thing.may_open_entrance && starts && !is_said {
        entrance(task)
    } else {
        task
    })
}

fn of_kind(thing: &Thing, act: Act, level: Option<f64>) -> Option<Task> {
    match &*thing.domain {
        "light" => light(thing, act, level),
        "switch" | "input_boolean" => on_or_off(act),
        "fan" => match act {
            Act::Level if has(thing, fan::SET_SPEED) => {
                Some(with("set_percentage", [("percentage", percent(level)?)]))
            }
            Act::On if has(thing, fan::TURN_ON) => on_or_off(act),
            Act::Off if has(thing, fan::TURN_OFF) => on_or_off(act),
            _ => None,
        },
        "media_player" => match act {
            Act::On if has(thing, media_player::TURN_ON) => on_or_off(act),
            Act::Off if has(thing, media_player::TURN_OFF) => on_or_off(act),
            _ => None,
        },
        "climate" => heating(thing, act, level),
        "cover" => moving(thing, act, level),
        "lock" => match act {
            Act::Lock => Some(plain("lock")),
            // A lock that cannot pull the latch is opened by hand from there.
            Act::Open if has(thing, lock::OPEN) => Some(entrance(plain("open"))),
            Act::Unlock | Act::Open => Some(entrance(plain("unlock"))),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `thing` can do one of `features`. What the hub takes one for that
/// does not say, this does as well (`feature` of cave-home-hub).
fn has(thing: &Thing, features: u32) -> bool {
    let said = thing.attributes.get("supported_features");
    let said = said.and_then(Value::as_u64).unwrap_or_else(|| {
        let has_position = thing.attributes.contains_key("current_position");
        let position = if has_position { cover::SET_POSITION } else { 0 };
        let moves = cover::OPEN | cover::CLOSE | cover::STOP | position;
        if thing.domain == "cover" {
            moves.into()
        } else {
            0
        }
    });
    said & u64::from(features) != 0
}

fn entrance(task: Task) -> Task {
    Task {
        opens_entrance: true,
        ..task
    }
}

fn on_or_off(act: Act) -> Option<Task> {
    match act {
        Act::On => Some(plain("turn_on")),
        Act::Off => Some(plain("turn_off")),
        _ => None,
    }
}

/// `level` as whole percent, if it is so many.
fn percent(level: Option<f64>) -> Option<Value> {
    // By way of the list of them, so that 22.5 is none.
    let level = level?;
    (0..=100_u8)
        .find(|whole| (f64::from(*whole) - level).abs() < 1e-9)
        .map(Value::from)
}

fn light(thing: &Thing, act: Act, level: Option<f64>) -> Option<Task> {
    let modes = thing.attributes.get("supported_color_modes");
    // One that does not say is asked as if it could, by the hub as well.
    let can_be_dimmed = modes.and_then(Value::as_array).is_none_or(|modes| {
        let mut modes = modes.iter().filter_map(Value::as_str);
        modes.any(|mode| !["onoff", "unknown"].contains(&mode))
    });
    let step = |step: i64| with("turn_on", [("brightness_step_pct", step.into())]);
    match act {
        Act::On | Act::Off => on_or_off(act),
        Act::Level if can_be_dimmed => Some(with("turn_on", [("brightness_pct", percent(level)?)])),
        Act::Brighter if can_be_dimmed => Some(step(BRIGHTER)),
        // One that is off is as dark as it gets.
        Act::Darker if can_be_dimmed && thing.state == "on" => Some(step(-BRIGHTER)),
        _ => None,
    }
}

fn heating(thing: &Thing, act: Act, level: Option<f64>) -> Option<Task> {
    let to = |degrees: f64| {
        let is_beyond = |name, is: fn(f64, f64) -> bool| {
            thing.number(name).is_some_and(|limit| is(degrees, limit))
        };
        let is_possible =
            !is_beyond("min_temp", |a, b| a < b) && !is_beyond("max_temp", |a, b| a > b);
        (has(thing, climate::TARGET_TEMPERATURE) && is_possible)
            .then(|| with("set_temperature", [("temperature", json!(degrees))]))
    };
    // One that is off does not get warmer by it, and nobody would notice why.
    let step = |step: f64| {
        let now = thing.number("temperature")?;
        (thing.state != "off").then(|| to(now + step)).flatten()
    };
    match act {
        Act::On if has(thing, climate::TURN_ON) => on_or_off(act),
        Act::Off if has(thing, climate::TURN_OFF) => on_or_off(act),
        Act::Degrees => to(level?),
        Act::Warmer => step(WARMER),
        Act::Colder => step(-WARMER),
        _ => None,
    }
}

fn moving(thing: &Thing, act: Act, level: Option<f64>) -> Option<Task> {
    let class = thing.text("device_class");
    let is_awning = class == Some("awning");
    let act = match act {
        Act::Up if !is_awning => Act::Open,
        Act::Down if !is_awning => Act::Close,
        // An awning that is out is open, as in Home Assistant.
        Act::Out if is_awning => Act::Open,
        Act::In if is_awning => Act::Close,
        act => act,
    };
    let task = match act {
        Act::Open if has(thing, cover::OPEN) => plain("open_cover"),
        Act::Close if has(thing, cover::CLOSE) => plain("close_cover"),
        Act::Stop if has(thing, cover::STOP) => plain("stop_cover"),
        Act::Level if has(thing, cover::SET_POSITION) => {
            with("set_cover_position", [("position", percent(level)?)])
        }
        _ => return None,
    };
    let is_entrance = class.is_some_and(|class| ENTRANCES.contains(&class));
    let closes =
        matches!(act, Act::Close | Act::Stop) || task.data.get("position") == Some(&json!(0));
    Some(if is_entrance && !closes {
        entrance(task)
    } else {
        task
    })
}

/// What a thing says to a question that can be asked of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Says {
    Yes,
    No,
    /// It has not said, or does not answer.
    Nothing,
}

impl Says {
    const fn not(self) -> Self {
        match self {
            Self::Yes => Self::No,
            Self::No => Self::Yes,
            Self::Nothing => Self::Nothing,
        }
    }

    pub const fn so(self) -> Option<bool> {
        match self {
            Self::Yes => Some(true),
            Self::No => Some(false),
            Self::Nothing => None,
        }
    }
}

/// What `thing` says to `question`, `None` if that is nothing one can ask it.
pub fn knows(thing: &Thing, question: Question) -> Option<Says> {
    let is = |yes: &[&str], no: &[&str]| match &*thing.state {
        state if yes.contains(&state) => Says::Yes,
        state if no.contains(&state) => Says::No,
        _ => Says::Nothing,
    };
    let class = thing.text("device_class");
    let is_contact = |classes: &[&str]| {
        thing.domain == "binary_sensor" && class.is_some_and(|class| classes.contains(&class))
    };
    match question {
        Question::On => match &*thing.domain {
            "light" | "switch" | "input_boolean" | "fan" => Some(is(&["on"], &["off"])),
            "climate" | "media_player" => Some(match &*thing.state {
                "off" | "standby" => Says::No,
                "unknown" | "unavailable" => Says::Nothing,
                _ => Says::Yes,
            }),
            _ => None,
        },
        Question::Off => knows(thing, Question::On).map(Says::not),
        Question::Open => {
            if thing.domain == "cover" {
                // On its way it is not closed yet, or not any more.
                Some(is(&["open", "opening", "closing"], &["closed"]))
            } else {
                is_contact(&["door", "window", "garage_door", "opening"])
                    .then(|| is(&["on"], &["off"]))
            }
        }
        Question::Closed => knows(thing, Question::Open).map(Says::not),
        Question::Locked => {
            if thing.domain == "lock" {
                let not_locked = [
                    "unlocked",
                    "open",
                    "opening",
                    "unlocking",
                    "locking",
                    "jammed",
                ];
                Some(is(&["locked"], &not_locked))
            } else {
                is_contact(&["lock"]).then(|| is(&["off"], &["on"]))
            }
        }
        Question::Unlocked => knows(thing, Question::Locked).map(Says::not),
        Question::Warm => None,
    }
}

/// How warm it is where `thing` is, and in which unit.
pub fn degrees(thing: &Thing) -> Option<(f64, String)> {
    if thing.domain == "climate" {
        return Some((thing.number("current_temperature")?, "°C".to_owned()));
    }
    let measures = thing.domain == "sensor" && thing.text("device_class") == Some("temperature");
    let degrees = measures.then(|| thing.state.parse().ok()).flatten()?;
    let unit = thing.text("unit_of_measurement").unwrap_or("°C");
    Some((degrees, unit.to_owned()))
}
