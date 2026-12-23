// SPDX-License-Identifier: Apache-2.0
//! `fan` (`components/fan/__init__.py`).
//!
//! | service | takes |
//! |---|---|
//! | `turn_on` | `percentage`, `preset_mode` |
//! | `turn_off`, `toggle` | |
//! | `set_percentage` | `percentage` |
//! | `increase_speed`, `decrease_speed` | `percentage_step` |
//! | `set_preset_mode` | `preset_mode` |
//! | `oscillate` | `oscillating` |
//! | `set_direction` | `direction`: `forward` or `reverse` |
//!
//! A speed of 0 is off.

use super::{Choose, Kind, Service, always, byte, plain};
use crate::Command;
use crate::command::{Direction, Fan, Percent};
use crate::feature::fan::{DIRECTION, OSCILLATE, PRESET_MODE, SET_SPEED, TURN_OFF, TURN_ON};
use crate::service::{Entity, Field, Fields};

pub const FAN: Kind = Kind {
    domain: "fan",
    features: |_| 0,
    services: &[
        Service {
            name: "turn_on",
            takes: &[&["percentage", "preset_mode"]],
            needs: &[TURN_ON],
            read: on,
        },
        plain("turn_off", &[TURN_OFF], |_| {
            Ok(always(Command::Fan(Fan::Off)))
        }),
        plain("toggle", &[TURN_OFF, TURN_ON], |_| {
            Ok(Box::new(|fan| {
                Ok(Command::Fan(if fan.is("on") { Fan::Off } else { ON }))
            }))
        }),
        Service {
            name: "set_percentage",
            takes: &[&["percentage"]],
            needs: &[SET_SPEED],
            read: |fields| {
                Ok(always(Command::Fan(at(fields
                    .need("percentage")?
                    .percent()?))))
            },
        },
        Service {
            name: "increase_speed",
            takes: &[&["percentage_step"]],
            needs: &[SET_SPEED],
            read: |fields| by_a_step(Way::Faster, fields),
        },
        Service {
            name: "decrease_speed",
            takes: &[&["percentage_step"]],
            needs: &[SET_SPEED],
            read: |fields| by_a_step(Way::Slower, fields),
        },
        Service {
            name: "set_preset_mode",
            takes: &[&["preset_mode"]],
            needs: &[SET_SPEED, PRESET_MODE],
            read: |fields| {
                let mode = fields.need("preset_mode")?.text()?;
                Ok(Box::new(move |fan| {
                    let mode = fan.one_of_any("preset_modes", "preset_mode", &mode)?;
                    Ok(Command::Fan(Fan::Preset(mode)))
                }))
            },
        },
        Service {
            name: "oscillate",
            takes: &[&["oscillating"]],
            needs: &[OSCILLATE],
            read: |fields| {
                let oscillating = fields.need("oscillating")?.yes_or_no()?;
                Ok(always(Command::Fan(Fan::Oscillate(oscillating))))
            },
        },
        Service {
            name: "set_direction",
            takes: &[&["direction"]],
            needs: &[DIRECTION],
            read: |fields| {
                let field = fields.need("direction")?;
                let direction = match field.value().as_str() {
                    Some("forward") => Direction::Forward,
                    Some("reverse") => Direction::Reverse,
                    _ => return Err(field.takes("`forward` or `reverse`")),
                };
                Ok(always(Command::Fan(Fan::Direction(direction))))
            },
        },
    ],
};

/// On, as the fan likes.
const ON: Fan = Fan::On {
    speed: None,
    preset: None,
};

const fn at(speed: Percent) -> Fan {
    if speed.get() == 0 {
        Fan::Off
    } else {
        Fan::Speed(speed)
    }
}

/// `FanEntity.async_handle_turn_on_service`. A fan that has no speeds is not
/// asked for one.
fn on(fields: Fields<'_>) -> Result<Choose, String> {
    let speed = fields.get("percentage").map(Field::percent).transpose()?;
    let preset = fields.get("preset_mode").map(Field::text).transpose()?;
    Ok(Box::new(move |fan| {
        let preset = preset.as_deref();
        let preset = preset.map(|mode| fan.one_of_any("preset_modes", "preset_mode", mode));
        let preset = preset.transpose()?;
        let speed = speed.filter(|_| fan.can(SET_SPEED));
        if speed.is_some_and(|speed| speed.get() == 0) {
            return Ok(Command::Fan(Fan::Off));
        }
        Ok(Command::Fan(Fan::On { speed, preset }))
    }))
}

#[derive(Clone, Copy)]
enum Way {
    Faster,
    Slower,
}

impl Way {
    fn from(self, now: f64, step: f64) -> f64 {
        match self {
            Self::Faster => now + step,
            Self::Slower => now - step,
        }
    }
}

/// `FanEntity._async_adjust_speed`: by as much as the call wants, or to the
/// next of the speeds the fan has.
fn by_a_step(way: Way, fields: Fields<'_>) -> Result<Choose, String> {
    let step = fields.get("percentage_step").map(Field::percent);
    let step = step.transpose()?.map(|step| f64::from(step.get()));
    Ok(Box::new(move |fan| {
        let now = fan.number("percentage").unwrap_or(0.0);
        let speed = step.map_or_else(|| next(way, now, speeds(fan)), |step| way.from(now, step));
        let speed = Percent::new(byte(speed.clamp(0.0, 100.0)));
        Ok(Command::Fan(speed.map_or(Fan::Off, at)))
    }))
}

/// How many speeds `fan` has: 100, if it does not say how far they are from one
/// another.
fn speeds(fan: &Entity) -> f64 {
    let step = fan.number("percentage_step").filter(|step| *step > 0.0);
    step.map_or(100.0, |step| (100.0 / step).round().max(1.0))
}

/// The speed that is next to `now` for a fan with so many `speeds`:
/// `percentage_to_ranged_value` and `ranged_value_to_percentage` in
/// `util/percentage.py`.
fn next(way: Way, now: f64, speeds: f64) -> f64 {
    let place = way.from((now * speeds / 100.0).ceil(), 1.0);
    (place * 100.0 / speeds).floor()
}
