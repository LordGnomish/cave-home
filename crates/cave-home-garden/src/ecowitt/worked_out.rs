// SPDX-License-Identifier: Apache-2.0
// Portions of meteocalc (MIT): copyright 2016 Oleksii (Alex) Markov
// Portions of aioecowitt (Apache-2.0): copyright 2021 root@garbled.net, 2022 pvizeli@syshack.ch
//! What no station says and follows from what it says: how warm it feels, when dew
//! falls, how bright it is. The order and the numbers are those of
//! `aioecowitt/calc.py` 2026.6.0 (Apache-2.0) and `meteocalc` 1.1.0 (MIT), which it
//! asks: the formulas of the National Weather Service of the USA for the wind and the
//! heat, and that of Arden Buck for the dew.

use super::message::{amount, celsius, field, number, short};
use super::sensors::{Name, What};

/// One thing that a message says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// The end of the unique id.
    pub key: String,
    pub what: What,
    pub name: Name,
    /// The number in its name, 0 if it has none.
    pub channel: u8,
    /// `None` if nobody knows it.
    pub state: Option<String>,
}

const WINDCHILL: Name = Name::new(["Windchill", "Temperatur im Wind", "Rüzgârda sıcaklık"]);
const FEELS_LIKE: Name = Name::new([
    "Feels like Temperature",
    "Gefühlte Temperatur",
    "Hissedilen sıcaklık",
]);
const LIGHT: Name = Name::new(["Solar Lux", "Helligkeit", "Güneş ışığı"]);
const DEW: Name = Name::new(["Dewpoint", "Taupunkt", "Çiy noktası"]);
const DEW_INDOORS: Name = Name::new(["Indoor Dewpoint", "Taupunkt innen", "İç çiy noktası"]);
const DEW_ELSEWHERE: Name = Name::new(["Dewpoint #", "Taupunkt #", "Çiy noktası #"]);

/// W/m² in one lux of sunlight.
const LUX: f64 = 0.0079;

/// Add what follows from `fields` to `readings`.
pub fn add(fields: &[(String, String)], readings: &mut Vec<Reading>) {
    let mut add = |key: String, what, name, channel, state| {
        readings.push(Reading {
            key,
            what,
            name,
            channel,
            state,
        });
    };
    // Whether the station says it at all, and what.
    let said_as = |name: &str, read: fn(&str) -> Option<f64>| field(fields, name).map(read);
    let said = |name: &str| said_as(name, number);
    if let Some(sun) = said_as("solarradiation", amount) {
        let light = sun.and_then(|sun| short(sun / LUX));
        add(
            "solarradiation_lux".to_owned(),
            What::Light,
            LIGHT,
            0,
            light,
        );
    }
    let (warmth, humidity) = (said("tempf"), said_as("humidity", amount));
    if let (Some(warmth), Some(wind)) = (warmth, said_as("windspeedmph", amount)) {
        let both = warmth.zip(wind);
        let state = both.and_then(|(warmth, wind)| short(celsius(windchill(warmth, wind)?)));
        add(
            "windchillc".to_owned(),
            What::Temperature,
            WINDCHILL,
            0,
            state,
        );
        if let Some(humidity) = humidity {
            let all = both.zip(humidity);
            let state = all.and_then(|((warmth, wind), humidity)| {
                short(celsius(feels_like(warmth, humidity, wind)))
            });
            add(
                "tempfeelsc".to_owned(),
                What::Temperature,
                FEELS_LIKE,
                0,
                state,
            );
        }
    }
    let elsewhere = (1..=8).map(|number| (number.to_string(), DEW_ELSEWHERE, number));
    let here = [(String::new(), DEW, 0), ("in".to_owned(), DEW_INDOORS, 0)];
    for (place, name, channel) in here.into_iter().chain(elsewhere) {
        let both = (
            said(&format!("temp{place}f")),
            said(&format!("humidity{place}")),
        );
        if let (Some(warmth), Some(humidity)) = both {
            let state = warmth.zip(humidity).and_then(|(warmth, humidity)| {
                // From the temperature as it is shown.
                let warmth = number(&short(celsius(warmth))?)?;
                short(dewpoint(warmth, humidity)?)
            });
            add(
                format!("dewpoint{place}c"),
                What::Temperature,
                name,
                channel,
                state,
            );
        }
    }
}

/// How cold it feels in the wind, in °F. There is an answer up to 50 °F and from 3 mph
/// on.
fn windchill(warmth: f64, wind: f64) -> Option<f64> {
    if warmth > 50.0 || wind <= 3.0 {
        return None;
    }
    let wind = wind.powf(0.16);
    Some(0.4275f64.mul_add(
        warmth * wind,
        35.75f64.mul_add(-wind, 0.6215f64.mul_add(warmth, 35.74)),
    ))
}

/// How warm it feels in the damp, in °F.
fn heat_index(warmth: f64, humidity: f64) -> f64 {
    let simple = 0.094f64.mul_add(humidity, 1.2f64.mul_add(warmth - 68.0, warmth + 61.0)) / 2.0;
    if simple < 80.0 {
        return simple;
    }
    let (warmth_2, humidity_2) = (warmth * warmth, humidity * humidity);
    let parts = [
        -42.379,
        2.049_015_23 * warmth,
        10.143_331_27 * humidity,
        -0.224_755_41 * warmth * humidity,
        -6.837_83e-3 * warmth_2,
        -5.481_717e-2 * humidity_2,
        1.228_74e-3 * warmth_2 * humidity,
        8.5282e-4 * warmth * humidity_2,
        -1.99e-6 * warmth_2 * humidity_2,
    ];
    parts.iter().sum()
}

fn feels_like(warmth: f64, humidity: f64, wind: f64) -> f64 {
    match windchill(warmth, wind) {
        Some(windchill) => windchill,
        None if warmth >= 80.0 => heat_index(warmth, humidity),
        None => warmth,
    }
}

/// The temperature at which dew falls, in °C as `warmth`. The original has no answer
/// for air without any water, nor for more than all.
fn dewpoint(warmth: f64, humidity: f64) -> Option<f64> {
    if !(1.0..=100.0).contains(&humidity) {
        return None;
    }
    let (b, c) = if warmth > 0.0 {
        (17.368, 238.88)
    } else {
        (17.966, 247.15)
    };
    let part = (humidity / 100.0 * (b * warmth / (c + warmth)).exp()).ln();
    let dewpoint = c * part / (b - part);
    dewpoint.is_finite().then_some(dewpoint)
}
