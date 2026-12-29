// SPDX-License-Identifier: Apache-2.0
// Portions of airgradient (MIT): copyright 2024 AirGradient
//! What a monitor answers, in its older form and in its newer one.
//!
//! Port of `airgradient` 0.11.0 (`models.py::Measures`, `util.py::get_model_name`),
//! which Home Assistant 2026.12.3 uses.

use serde_json::{Map, Value};

/// The most a monitor says at once: usually it is a twentieth.
pub const REPORT: usize = 16 * 1024;

/// Nothing is as cold as this, in °C.
const COLDEST: f64 = -273.15;

/// The two ways to ask a monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Older,
    Newer,
}

impl Form {
    pub const fn path(self) -> &'static str {
        match self {
            Self::Older => "/measures/current",
            Self::Newer => "/api/v1/measures",
        }
    }

    pub const fn other(self) -> Self {
        match self {
            Self::Older => Self::Newer,
            Self::Newer => Self::Older,
        }
    }
}

/// What a monitor says. `None` is what it does not know, or what cannot be.
#[derive(Debug, Clone, PartialEq)]
pub struct Measures {
    pub serial: String,
    pub model: String,
    pub firmware: String,
    pub pm01: Option<f64>,
    pub pm02: Option<f64>,
    pub pm10: Option<f64>,
    pub pm003: Option<f64>,
    pub temperature: Option<f64>,
    pub humidity: Option<f64>,
    pub co2: Option<f64>,
    pub tvoc: Option<f64>,
    pub nox: Option<f64>,
    pub battery: Option<f64>,
}

impl Measures {
    /// What `answer` says, `None` if it is not from a monitor.
    pub fn read(form: Form, answer: &[u8]) -> Option<Self> {
        let said: Map<String, Value> = serde_json::from_slice(answer).ok()?;
        let text = |name: &str| said.get(name)?.as_str();
        // The first of these fields that has a value: what the monitor has
        // corrected itself stands before what its sensor has said.
        let any = |names: &[&str]| names.iter().find_map(|name| said.get(*name)?.as_f64());
        let amount = |names: &[&str]| any(names).filter(|value| *value >= 0.0);
        let (serial, dust, temperature, humidity, co2): (_, &[_], &[_], &[_], _) = match form {
            Form::Older => (
                "serialno",
                &["pm02Compensated", "pm02"],
                &["atmpCompensated", "atmp"],
                &["rhumCompensated", "rhum"],
                "rco2",
            ),
            Form::Newer => (
                "serialNumber",
                &["pm25"],
                &["temperature"],
                &["humidity"],
                "co2",
            ),
        };
        let serial = text(serial).filter(|serial| is_serial(serial))?;
        Some(Self {
            serial: serial.to_owned(),
            model: text("model")?.to_owned(),
            firmware: text("firmware")?.to_owned(),
            pm01: amount(&["pm01"]),
            pm02: amount(dust),
            pm10: amount(&["pm10"]),
            pm003: amount(&["pm003Count"]),
            temperature: any(temperature).filter(|degrees| *degrees > COLDEST),
            humidity: amount(humidity),
            co2: amount(&[co2]),
            tvoc: amount(&["tvocIndex"]),
            nox: amount(&["noxIndex"]),
            battery: amount(&["battPercent"]),
        })
    }

    /// What people call this model.
    pub fn model_name(&self) -> Option<&'static str> {
        let model = &self.model;
        if model.starts_with("I-9PSL") {
            Some("AirGradient ONE")
        } else if model.starts_with("O-1") {
            Some("AirGradient Open Air")
        } else if model.starts_with("P-1PSG") {
            Some("AirGradient Go")
        } else if model.contains("DIY") {
            Some("AirGradient DIY")
        } else {
            None
        }
    }
}

/// A serial number is the address of the network card without its colons.
fn is_serial(text: &str) -> bool {
    (1..=32).contains(&text.len()) && text.bytes().all(|letter| letter.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::{Form, Map, Measures, Value, is_serial};

    /// The compared answers have each of these only in some of them.
    #[test]
    fn what_a_monitor_has_to_say_to_be_one() {
        let read = |text: &str| Measures::read(Form::Newer, text.as_bytes()).is_some();
        assert!(read(
            r#"{"serialNumber": "5e005301", "model": "", "firmware": ""}"#
        ));
        for text in [
            "",
            "null",
            "[]",
            r#"{"model": "I-9PSL", "firmware": "4"}"#,
            r#"{"serialNumber": "", "model": "I-9PSL", "firmware": "4"}"#,
            r#"{"serialNumber": 5301, "model": "I-9PSL", "firmware": "4"}"#,
            r#"{"serialNumber": "5e-00", "model": "I-9PSL", "firmware": "4"}"#,
            r#"{"serialNumber": "5e005301", "firmware": "4"}"#,
            r#"{"serialNumber": "5e005301", "model": "I-9PSL"}"#,
            r#"{"serialno": "5e005301", "model": "I-9PSL", "firmware": "4"}"#,
        ] {
            assert!(!read(text), "{text}");
        }
    }

    #[test]
    fn a_serial_number_has_an_end() {
        assert!(is_serial(&"5".repeat(32)));
        assert!(!is_serial(&"5".repeat(33)));
    }

    /// Air with nothing in it would be good, and dry.
    #[test]
    fn only_the_temperature_is_below_0() -> Result<(), &'static str> {
        for (form, names) in [
            (
                Form::Older,
                "serialno pm02Compensated atmpCompensated rhumCompensated rco2",
            ),
            (Form::Newer, "serialNumber pm25 temperature humidity co2"),
        ] {
            let same = "pm01 pm10 pm003Count tvocIndex noxIndex battPercent";
            let names = names.split(' ').chain(same.split(' '));
            let mut said: Map<_, _> = names.map(|name| (name.to_owned(), (-1).into())).collect();
            for name in ["serialno", "serialNumber", "model", "firmware"] {
                said.insert(name.to_owned(), "5e005301".into());
            }
            let read = Measures::read(form, Value::Object(said).to_string().as_bytes());
            let read = read.ok_or("no monitor")?;
            assert_eq!(read.temperature, Some(-1.0));
            let dust = [read.pm01, read.pm02, read.pm10, read.pm003];
            assert_eq!(dust, [None; 4]);
            let others = [read.humidity, read.co2, read.tvoc, read.nox, read.battery];
            assert_eq!(others, [None; 5]);
        }
        Ok(())
    }

    /// A heating is not to go on by it.
    #[test]
    fn a_temperature_that_cannot_be_is_none() -> Result<(), &'static str> {
        let start = r#"{"serialNumber": "5e005301", "model": "", "firmware": "", "temperature": "#;
        for (said, expected) in [("-1000", None), ("-273.15", None), ("-40.5", Some(-40.5))] {
            let read = Measures::read(Form::Newer, format!("{start}{said}}}").as_bytes());
            assert_eq!(read.ok_or("no monitor")?.temperature, expected, "{said}");
        }
        Ok(())
    }
}
