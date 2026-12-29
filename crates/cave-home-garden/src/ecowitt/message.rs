// SPDX-License-Identifier: Apache-2.0
// Portions of aioecowitt (Apache-2.0): copyright 2021 root@garbled.net, 2022 pvizeli@syshack.ch
//! What a station sends, and what of it can be read.

use super::sensors::{self, What};
use super::worked_out::{self, Reading};
use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};

/// What has become of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// The home knows what it says.
    Taken,
    /// It does not say from which station it is.
    NoStation,
    /// There are [`MOST_STATIONS`](super::MOST_STATIONS) others already.
    TooMany,
    /// The home does not run any more.
    Stopped,
}

/// As much of a text that a station says of itself is shown.
const LONGEST: usize = 64;

/// The longest key. That of a station has 32 digits.
const LONGEST_KEY: usize = 64;

/// The fields that tell the version of a station (`VERSION_FIELDS`,
/// `aioecowitt/station.py`).
const VERSION: &str = "ws90_ver";

/// Who sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Station {
    /// What tells it from all others, for ever: its `PASSKEY`.
    pub key: String,
    pub model: String,
    pub version: Option<String>,
}

impl Station {
    /// `None` if the message does not say it.
    pub fn of(fields: &[(String, String)]) -> Option<Self> {
        let key = field(fields, "PASSKEY")?;
        let is_one = (1..=LONGEST_KEY).contains(&key.len())
            && key.bytes().all(|byte| byte.is_ascii_alphanumeric());
        let model = shown(field(fields, "model")?)?;
        is_one.then(|| Self {
            key: key.to_owned(),
            model,
            version: field(fields, VERSION).and_then(shown),
        })
    }
}

/// The first field of this name, as in the original.
pub fn field<'f>(fields: &'f [(String, String)], name: &str) -> Option<&'f str> {
    let mut found = fields.iter().filter(|(field, _)| field == name);
    found.next().map(|(_, value)| &**value)
}

/// `text` for a person, `None` if there is nothing of it.
fn shown(text: &str) -> Option<String> {
    let text = text.chars().filter(|letter| !letter.is_control());
    let text: String = text.take(LONGEST).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Everything that `fields` say, and what follows from it. A value that is none is
/// there as well: it is not known.
pub fn readings(fields: &[(String, String)]) -> Vec<Reading> {
    let mut readings: Vec<Reading> = Vec::new();
    for (name, value) in fields {
        let Some((sensor, channel)) = sensors::of(name) else {
            continue;
        };
        let key = sensor.key(channel);
        if readings.iter().all(|reading| reading.key != key) {
            readings.push(Reading {
                key,
                what: sensor.what,
                name: sensor.name,
                channel,
                state: state(sensor.what, value),
            });
        }
    }
    worked_out::add(fields, &mut readings);
    readings
}

/// `value`, a number with a point, if it is one.
pub fn number(value: &str) -> Option<f64> {
    let number: f64 = value.trim().parse().ok()?;
    number.is_finite().then_some(number)
}

/// `value` with one place behind the point, as the original has it.
pub fn short(value: f64) -> Option<String> {
    let text = format!("{value:.1}");
    value.is_finite().then(|| match &*text {
        "-0.0" => "0.0".to_owned(),
        _ => text,
    })
}

/// The same for what cannot be less than nothing, such as wind and rain. Some stations
/// say something else when they have no sensor for it, and nobody is to take that for
/// calm.
pub fn amount(value: &str) -> Option<f64> {
    number(value).filter(|number| *number >= 0.0)
}

/// °C.
pub fn celsius(fahrenheit: f64) -> f64 {
    (fahrenheit - 32.0) * 5.0 / 9.0
}

/// What `value` is as a state, `None` if nobody can read it. The numbers in here are
/// those of `aioecowitt/calc.py`, and for the dryness that of Home Assistant.
fn state(what: What, value: &str) -> Option<String> {
    let whole = || value.trim().parse::<i64>().ok();
    let count = || whole().filter(|number| *number >= 0);
    let on_off = |is_on| if is_on { "on" } else { "off" }.to_owned();
    match what {
        What::Temperature => short(celsius(number(value)?)),
        // Without any pressure it would not be air.
        What::Pressure => short(number(value).filter(|value| *value > 0.0)? * 33.86),
        What::Dryness => short(number(value)? * 33.863_89),
        What::RainCounted | What::Rain | What::RainRate => short(amount(value)? * 25.4),
        What::Speed => short(amount(value)? * 1.609_34),
        What::Radiation | What::Light | What::Dust(_) | What::Volts => {
            // With a point also if nothing stands behind it.
            amount(value).map(|value| format!("{value:?}"))
        }
        What::Humidity
        | What::Moisture
        | What::Direction
        | What::Uv
        | What::Co2
        | What::Conductivity
        | What::Share
        | What::Kilometres
        | What::Strikes
        | What::Count => count().map(|value| value.to_string()),
        // The snow can be below the place from which it is measured.
        What::Millimetres => whole().map(|value| value.to_string()),
        What::Bars => count()?.checked_mul(20).map(|value| value.to_string()),
        What::Moment => moment(whole()?),
        What::Low => number(value).map(|value| on_off(value != 0.0)),
        What::Wet | What::Raining => whole().map(|value| on_off(value != 0)),
    }
}

/// So many seconds after 1970, as a state has it.
fn moment(seconds: i64) -> Option<String> {
    let format = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]+00:00");
    let moment = OffsetDateTime::from_unix_timestamp(seconds).ok()?;
    moment.to_offset(UtcOffset::UTC).format(format).ok()
}
