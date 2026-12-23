// SPDX-License-Identifier: Apache-2.0
//! What `OpenDTU` says over its web interface, from its documentation:
//! <https://www.opendtu.solar/firmware/web_api/>, and for what the names mean
//! <https://www.opendtu.solar/firmware/mqtt_topics/>. The source of `OpenDTU` is
//! GPL and was not opened (ADR-002).
//!
//! `/api/livedata/status` has a list of inverters, and with `?inv=` and a
//! serial number behind it the same with everything one of them measures: its
//! output (`AC`), its inputs with a panel at each (`DC`), and itself (`INV`).
//! Every value is an object with the number in `v` and its unit in `u`.

use cave_home_energy::tidy;
use serde_json::{Value, json};

/// More inverters than a small computer with a radio can ask.
const MOST_INVERTERS: usize = 32;
/// More inputs than an inverter has.
const MOST_PANELS: usize = 8;

/// The kind of limit that is a part of what the inverter can do, and that the
/// inverter forgets in the night: the only one the documentation has a number
/// for.
const RELATIVE_UNTIL_NIGHT: u8 = 1;

/// One inverter. `None` is what is not said.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Inverter {
    pub serial: String,
    pub name: Option<String>,
    /// Whether it answers to `OpenDTU`.
    pub is_reachable: bool,
    pub is_producing: bool,
    /// Whether `OpenDTU` asks it at all.
    pub is_asked: bool,
    /// In percent of what it can do.
    pub limit: Option<f64>,
    /// `None` if this answer has no measurements.
    pub measures: Option<Measures>,
}

/// What an inverter measures, in W, V, A, Hz, °C, % and kWh.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Measures {
    pub power: Option<f64>,
    pub voltage: Option<f64>,
    pub current: Option<f64>,
    pub frequency: Option<f64>,
    pub dc_power: Option<f64>,
    pub temperature: Option<f64>,
    pub efficiency: Option<f64>,
    pub yields: Yields,
    pub panels: Vec<Panel>,
}

/// What has been made, in kWh.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Yields {
    pub day: Option<f64>,
    pub total: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Panel {
    /// What the household calls it.
    pub name: Option<String>,
    pub power: Option<f64>,
    pub voltage: Option<f64>,
    pub current: Option<f64>,
    pub yields: Yields,
}

/// The inverters in an answer, `None` if it is none.
pub fn inverters(answer: &[u8]) -> Option<Vec<Inverter>> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    let inverters = answer.get("inverters")?.as_array()?;
    let inverters = inverters.iter().filter_map(inverter);
    Some(inverters.take(MOST_INVERTERS).collect())
}

fn inverter(says: &Value) -> Option<Inverter> {
    let serial = says.get("serial")?.as_str()?;
    // It becomes a part of an address and of an id.
    let is_serial = (1..=20).contains(&serial.len())
        && serial.chars().all(|letter| letter.is_ascii_alphanumeric());
    let is = |key: &str| says.get(key).and_then(Value::as_bool);
    let number = |key: &str| says.get(key).and_then(Value::as_f64);
    // It is below 0 as long as the limit is not known.
    let is_known = number("limit_absolute").is_none_or(|watts| watts >= 0.0);
    is_serial.then(|| Inverter {
        serial: serial.to_owned(),
        name: says.get("name").and_then(Value::as_str).and_then(tidy),
        is_reachable: is("reachable").unwrap_or(false),
        is_producing: is("producing").unwrap_or(false),
        is_asked: is("poll_enabled").unwrap_or(true),
        limit: number("limit_relative").filter(|_| is_known),
        measures: says.get("AC").map(|_| measures(says)),
    })
}

fn measures(says: &Value) -> Measures {
    let of = |part: &str, name: &str| measure(says.get(part)?.get("0")?, name);
    let inputs = says.get("DC").and_then(Value::as_object);
    let mut panels = Vec::new();
    // In the order of their numbers, up to the first one that is not there.
    for number in 0..MOST_PANELS {
        let Some(input) = inputs.and_then(|inputs| inputs.get(&number.to_string())) else {
            break;
        };
        let name = input.get("name").and_then(|name| name.get("u"));
        panels.push(Panel {
            name: name.and_then(Value::as_str).and_then(tidy),
            power: measure(input, "Power"),
            voltage: measure(input, "Voltage"),
            current: measure(input, "Current"),
            yields: yields(Some(input)),
        });
    }
    Measures {
        power: of("AC", "Power"),
        voltage: of("AC", "Voltage"),
        current: of("AC", "Current"),
        frequency: of("AC", "Frequency"),
        dc_power: of("INV", "Power DC"),
        temperature: of("INV", "Temperature"),
        efficiency: of("INV", "Efficiency"),
        yields: yields(says.get("INV").and_then(|all| all.get("0"))),
        panels,
    }
}

/// What has been made on the day and in total. After `OpenDTU` has started, all
/// numbers are 0 until the inverter has answered. That would look like
/// counters that begin again, so nothing is known as long as the total is 0.
fn yields(says: Option<&Value>) -> Yields {
    let of = |name| says.and_then(|says| measure(says, name));
    let total = of("YieldTotal").filter(|total| *total > 0.0);
    Yields {
        day: total.and_then(|_| of("YieldDay")),
        total,
    }
}

/// The value `name` in `of`: power in W, energy in kWh, and anything else as
/// it is.
fn measure(of: &Value, name: &str) -> Option<f64> {
    let measure = of.get(name)?;
    let value = measure.get("v")?.as_f64()?;
    let factor = match measure.get("u").and_then(Value::as_str) {
        Some("Wh") => 0.001,
        Some("kW" | "MWh") => 1000.0,
        _ => 1.0,
    };
    Some(value * factor)
}

/// The form that has the inverter `serial` make at most `percent` of what it
/// can.
pub fn limit(serial: &str, percent: f64) -> String {
    let limit = json!({
        "serial": serial,
        "limit_type": RELATIVE_UNTIL_NIGHT,
        "limit_value": percent,
    });
    format!("data={limit}")
}

/// Whether `OpenDTU` has taken an order.
pub fn is_taken(answer: &[u8]) -> bool {
    let answer: Option<Value> = serde_json::from_slice(answer).ok();
    answer.is_some_and(|answer| answer.get("type").and_then(Value::as_str) == Some("success"))
}
