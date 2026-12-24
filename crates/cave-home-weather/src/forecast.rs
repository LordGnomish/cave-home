// SPDX-License-Identifier: Apache-2.0
//! A forecast of MET Norway, and what of it belongs to an hour or a day.
//!
//! The answer is a list of moments, hour by hour for two or three days and every
//! six hours for the days behind them. Each has the weather at that moment, and
//! what the next hour, the next six or the next twelve bring
//! (<https://docs.api.met.no/doc/locationforecast/datamodel.html>). Any value can
//! be missing.
//!
//! What becomes of it is what the integration `met` of Home Assistant 2026.5.2
//! shows, with what `PyMetno` 0.14 (MIT) reads out of an answer for it, but for
//! these things:
//!
//! - The condition of a day is that of its afternoon from noon on, and not of the
//!   one hour behind noon.
//! - The rain of a day counts each hour once, also where the steps of an hour go
//!   over into those of six.
//! - The highest and the lowest temperature of a day are also those between two
//!   moments, where the answer has them.
//! - The hours are those for which there is a forecast by the hour, from the one
//!   that has begun on, and the days all those with an afternoon.
//! - Heavy rain is `pouring`, as the table of the integration says. `PyMetno`
//!   makes `rainy` of it before that is asked.

use crate::condition::condition;
use cave_home_hub::Clock;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::time;

const HOUR: i64 = 3600;

/// The most moments that are read. There are fewer than a hundred.
const MOST: usize = 2000;

#[derive(Deserialize)]
struct Answer {
    properties: Properties,
}

#[derive(Deserialize)]
struct Properties {
    timeseries: Vec<Value>,
}

#[derive(Deserialize)]
struct Entry {
    time: String,
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    instant: Instant,
    next_1_hours: Option<Next>,
    next_6_hours: Option<Next>,
    next_12_hours: Option<Next>,
}

#[derive(Deserialize)]
struct Instant {
    #[serde(default)]
    details: Details,
}

#[derive(Deserialize)]
struct Next {
    #[serde(default)]
    summary: Summary,
    #[serde(default)]
    details: Period,
}

#[derive(Default, Deserialize)]
struct Summary {
    symbol_code: Option<String>,
}

/// The weather at a moment, in degrees Celsius, hPa, per cent, metres in a
/// second and degrees of the compass.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Details {
    air_temperature: Option<f64>,
    apparent_air_temperature: Option<f64>,
    dew_point_temperature: Option<f64>,
    relative_humidity: Option<f64>,
    air_pressure_at_sea_level: Option<f64>,
    cloud_area_fraction: Option<f64>,
    ultraviolet_index_clear_sky: Option<f64>,
    wind_speed: Option<f64>,
    wind_speed_of_gust: Option<f64>,
    wind_from_direction: Option<f64>,
}

/// What some hours bring, in millimetres and per cent.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Period {
    precipitation_amount: Option<f64>,
    probability_of_precipitation: Option<f64>,
    air_temperature_max: Option<f64>,
    air_temperature_min: Option<f64>,
}

/// The same with what the sky looks like.
#[derive(Debug, Clone, PartialEq)]
struct Hours {
    condition: Option<&'static str>,
    of: Period,
}

#[derive(Debug, Clone, PartialEq)]
struct Step {
    /// The second it is about.
    at: i64,
    now: Details,
    one: Option<Hours>,
    six: Option<Hours>,
    twelve: Option<Hours>,
}

/// A forecast that has been read.
#[derive(Debug, Clone, PartialEq)]
pub struct Forecast(Vec<Step>);

impl Step {
    fn of(entry: Value) -> Option<Self> {
        let entry: Entry = serde_json::from_value(entry).ok()?;
        let hours = |next: Option<Next>| {
            let next = next?;
            let symbol = next.summary.symbol_code;
            Some(Hours {
                condition: symbol.as_deref().and_then(condition),
                of: next.details,
            })
        };
        Some(Self {
            at: OffsetDateTime::parse(&entry.time, &Rfc3339)
                .ok()?
                .unix_timestamp(),
            now: entry.data.instant.details,
            one: hours(entry.data.next_1_hours),
            six: hours(entry.data.next_6_hours),
            twelve: hours(entry.data.next_12_hours),
        })
    }

    /// The shortest time it says something about.
    fn next(&self) -> Option<&Hours> {
        self.one
            .as_ref()
            .or(self.six.as_ref())
            .or(self.twelve.as_ref())
    }

    /// The condition from now on.
    fn condition(&self) -> Option<&'static str> {
        let mut all = [&self.one, &self.six, &self.twelve].into_iter().flatten();
        all.find_map(|hours| hours.condition)
    }
}

/// `number` with so many digits behind the point.
fn rounded(number: f64, digits: usize) -> f64 {
    let rounded = format!("{number:.digits$}").parse().unwrap_or(number);
    // There is no temperature of minus nothing.
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// A speed in kilometres in an hour.
fn speed(metres: f64) -> Value {
    json!(rounded(metres * 3.6, 2))
}

fn whole(number: f64) -> Value {
    json!(format!("{number:.0}").parse::<i64>().unwrap_or_default())
}

fn degrees(number: f64) -> Value {
    json!(rounded(number, 1))
}

fn amount(millimetres: f64) -> Value {
    json!(rounded(millimetres, 2))
}

fn as_it_is(number: f64) -> Value {
    json!(number)
}

/// More than anything about the weather. Beyond it there is a mistake.
const SENSE: f64 = 100_000.0;

/// The name of a value in the state and in a forecast, and how it is written.
type Said = (&'static str, Option<f64>, fn(f64) -> Value);

/// What the state and a forecast by the hour have in common.
fn about(now: &Details) -> [Said; 10] {
    [
        ("temperature", now.air_temperature, degrees),
        (
            "apparent_temperature",
            now.apparent_air_temperature,
            degrees,
        ),
        ("dew_point", now.dew_point_temperature, degrees),
        ("humidity", now.relative_humidity, whole),
        ("pressure", now.air_pressure_at_sea_level, |n| {
            json!(rounded(n, 2))
        }),
        ("cloud_coverage", now.cloud_area_fraction, as_it_is),
        ("uv_index", now.ultraviolet_index_clear_sky, as_it_is),
        ("wind_speed", now.wind_speed, speed),
        ("wind_gust_speed", now.wind_speed_of_gust, speed),
        ("wind_bearing", now.wind_from_direction, as_it_is),
    ]
}

fn say(said: &mut Map<String, Value>, values: &[Said]) {
    for (name, value, write) in values {
        if let Some(value) = value.filter(|value| value.abs() < SENSE) {
            said.insert((*name).to_owned(), write(value));
        }
    }
}

/// A moment as it is written in a forecast.
pub fn moment(second: i64) -> Value {
    let moment = OffsetDateTime::from_unix_timestamp(second).ok();
    let text = moment.and_then(|moment| moment.format(&Rfc3339).ok());
    // As Python writes it.
    json!(text.unwrap_or_default().replace('Z', "+00:00"))
}

/// The weather at a moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Now {
    pub condition: Option<&'static str>,
    pub attributes: Map<String, Value>,
    /// The second from which on something else is said.
    pub until: i64,
}

impl Forecast {
    /// The forecast in `bytes`. A moment that makes no sense is left out.
    ///
    /// Returns `None` if there is nothing else in it.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let answer: Answer = serde_json::from_slice(bytes).ok()?;
        let entries = answer.properties.timeseries.into_iter().take(MOST);
        let mut steps: Vec<Step> = entries.filter_map(Step::of).collect();
        steps.sort_by_key(|step| step.at);
        steps.dedup_by_key(|step| step.at);
        (!steps.is_empty()).then_some(Self(steps))
    }

    /// The place of what is said about `second`. `None` behind the end, and more
    /// than an hour before the start.
    fn place(&self, second: i64) -> Option<usize> {
        let place = self.0.partition_point(|step| step.at <= second);
        // One that begins in some minutes is the nearest there is.
        let place = place.saturating_sub(1);
        let step = self.0.get(place)?;
        (step.at - second <= HOUR && second < self.end(place)?).then_some(place)
    }

    /// Until when the step at `place` is the nearest one. The last is so for an
    /// hour.
    fn end(&self, place: usize) -> Option<i64> {
        let next = self.0.get(place + 1).map(|step| step.at);
        next.or_else(|| Some(self.0.get(place)?.at + HOUR))
    }

    /// What it says about `second`. `None` if that is nothing.
    pub fn now(&self, second: i64) -> Option<Now> {
        let place = self.place(second)?;
        let step = self.0.get(place)?;
        let mut attributes = Map::new();
        say(&mut attributes, &about(&step.now));
        Some(Now {
            condition: step.condition(),
            attributes,
            until: self.end(place)?,
        })
    }

    /// Everything from the step of `second` on.
    fn from(&self, second: i64) -> &[Step] {
        let place = self.place(second);
        place
            .and_then(|place| self.0.get(place..))
            .unwrap_or_default()
    }

    /// The hours from the one of `second` on.
    pub fn hourly(&self, second: i64) -> Vec<Value> {
        let hours = self.from(second).iter();
        let hours = hours.filter_map(|step| Some((step, step.one.as_ref()?)));
        let hours = hours.map(|(step, hour)| {
            let mut said = Map::from_iter([("datetime".to_owned(), moment(step.at))]);
            said.extend(hour.condition.map(|it| ("condition".to_owned(), json!(it))));
            say(&mut said, &about(&step.now));
            let of = &hour.of;
            say(
                &mut said,
                &[
                    ("precipitation", of.precipitation_amount, amount),
                    (
                        "precipitation_probability",
                        of.probability_of_precipitation,
                        whole,
                    ),
                ],
            );
            Value::Object(said)
        });
        hours.collect()
    }

    /// The days from the one of `second` on, by the clock of the home. The first
    /// one has what is left of it.
    pub fn daily(&self, clock: &Clock, second: i64) -> Vec<Value> {
        let show = |second| {
            let moment = OffsetDateTime::from_unix_timestamp(second);
            clock.show(moment.unwrap_or(OffsetDateTime::UNIX_EPOCH))
        };
        let today = show(second).date();
        let steps = self.from(second).iter().map(|step| Shown {
            at: show(step.at),
            six_end: show(step.at + 6 * HOUR),
            step,
        });
        let steps: Vec<Shown<'_>> = steps.collect();
        let days = steps.chunk_by(|one, next| one.at.date() == next.at.date());
        let days = days.filter(|day| day.iter().all(|one| one.at.date() >= today));
        days.filter_map(day).collect()
    }
}

/// A step on the clock of the home.
struct Shown<'f> {
    at: OffsetDateTime,
    /// When the next six hours are over.
    six_end: OffsetDateTime,
    step: &'f Step,
}

impl Shown<'_> {
    /// What the next six hours bring, if they are all of one day.
    fn six(&self) -> Option<&Period> {
        let end = self.six_end;
        let is_one_day = end.date() == self.at.date() || end.time() == time!(0:00);
        self.step
            .six
            .as_ref()
            .filter(|_| is_one_day)
            .map(|six| &six.of)
    }
}

fn most(numbers: impl Iterator<Item = f64>) -> Option<f64> {
    numbers.reduce(f64::max)
}

/// What a forecast says about a day of which it has these `steps`. `None` for
/// one that ends for it before the afternoon.
fn day(steps: &[Shown<'_>]) -> Option<Value> {
    let noon = steps.iter().find(|one| one.at.time() >= time!(12:00))?;
    let afternoon = noon.step;
    afternoon.next()?;
    let sky = [&afternoon.six, &afternoon.one, &afternoon.twelve];
    let sky = sky.into_iter().flatten().find_map(|hours| hours.condition);
    let at = |value: fn(&Details) -> Option<f64>| {
        steps.iter().filter_map(move |one| value(&one.step.now))
    };
    let six =
        |value: fn(&Period) -> Option<f64>| steps.iter().filter_map(move |one| value(one.six()?));
    let highest = at(|now| now.air_temperature).chain(six(|six| six.air_temperature_max));
    let lowest = at(|now| now.air_temperature).chain(six(|six| six.air_temperature_min));
    let (rain, probability) = rain(steps);
    let noon = noon.at.replace_time(time!(12:00)).unix_timestamp();
    let mut said = Map::from_iter([("datetime".to_owned(), moment(noon))]);
    said.extend(sky.map(|it| ("condition".to_owned(), json!(it))));
    say(
        &mut said,
        &[
            ("temperature", most(highest), degrees),
            ("templow", lowest.reduce(f64::min), degrees),
            ("humidity", afternoon.now.relative_humidity, whole),
            ("precipitation", rain, amount),
            ("precipitation_probability", probability, whole),
            (
                "uv_index",
                most(at(|now| now.ultraviolet_index_clear_sky)),
                as_it_is,
            ),
            ("wind_speed", most(at(|now| now.wind_speed)), speed),
            (
                "wind_gust_speed",
                most(at(|now| now.wind_speed_of_gust)),
                speed,
            ),
            ("wind_bearing", afternoon.now.wind_from_direction, as_it_is),
        ],
    );
    Some(Value::Object(said))
}

/// How much falls in the hours that begin at `steps`, each counted once, and how
/// likely it is.
fn rain(steps: &[Shown<'_>]) -> (Option<f64>, Option<f64>) {
    let (mut sum, mut probability, mut covered) = (None, None, i64::MIN);
    for Shown { step, .. } in steps {
        let hours = step.one.as_ref().map(|one| (1, one));
        let hours = hours.or_else(|| step.six.as_ref().map(|six| (6, six)));
        let Some((count, hours)) = hours.filter(|_| step.at >= covered) else {
            continue;
        };
        covered = step.at + count * HOUR;
        if let Some(amount) = hours.of.precipitation_amount {
            sum = Some(sum.unwrap_or(0.0) + amount);
        }
        let chance = hours.of.probability_of_precipitation;
        probability = most(probability.into_iter().chain(chance));
    }
    (sum, probability)
}

#[cfg(test)]
mod tests;
