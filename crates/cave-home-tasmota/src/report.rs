// SPDX-License-Identifier: Apache-2.0
//! What one message says, as far as the documentation explains it.
//!
//! A payload can be anything. What cannot be read is left out, and what can
//! be read next to it counts all the same.
//!
//! What JSON says is decided by its keys and not by the topic it arrives on:
//! `SetOption4` moves the answer to `Power` from `RESULT` to `POWER`, and
//! `Status0` puts the answers of eleven topics into one message. Keys are
//! compared letter by letter, because `Power` is a number of watts or the
//! output of another device, and `POWER` one of this device.

use crate::address::MacAddress;
use crate::light::LightReport;
use crate::message::Incoming;
use crate::output::Output;
use crate::question::Question;
use crate::text::setting;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

type Values = Map<String, Value>;

#[derive(Debug, Default)]
pub struct Report {
    pub online: Option<bool>,
    /// The device says until when it will sleep. Nothing comes after that.
    pub is_going_to_sleep: bool,
    pub address: Option<MacAddress>,
    pub device_name: Option<String>,
    pub output_names: BTreeMap<Output, String>,
    pub model: Option<String>,
    pub firmware: Option<String>,
    /// The word each output has for its state, `None` if there is an output
    /// and no word that can be read.
    pub outputs: BTreeMap<Output, Option<String>>,
    /// The household's own words for off and on, `StateText1` and
    /// `StateText2`.
    pub off_word: Option<String>,
    pub on_word: Option<String>,
    pub light: LightReport,
    /// All outputs the device has are in it, and the light if it has one.
    pub is_complete: bool,
    /// The name of its template, whether that is in use or not.
    pub template: Option<String>,
    /// Whether it is set up with the template, module 0 (documentation,
    /// Modules).
    pub uses_template: Option<bool>,
    /// The questions it answers, with something of use or not.
    pub answers: Vec<Question>,
}

impl Report {
    pub fn read(message: &Incoming<'_>) -> Self {
        let mut report = Self::default();
        let Some(text) = message.text() else {
            return report;
        };
        if message.is_last_will() {
            report.online = match text {
                "Online" => Some(true),
                // An empty one takes away what was retained: the device has
                // moved to another topic (`SetOption10`).
                "Offline" | "" => Some(false),
                _ => None,
            };
            return report;
        }
        // The keys in it are names of sensors. The household can choose them
        // (`SwitchText<x>`), and may have chosen `POWER`.
        if message.about == "SENSOR" {
            return report;
        }
        match serde_json::from_str(text).unwrap_or_else(|_| Value::from(text)) {
            Value::Object(values) => report.read_values(message.about, &values),
            value => {
                let output = Output::in_name(message.about, "POWER");
                if let (Some(output), Some(word)) = (output, word(&value)) {
                    report.outputs.insert(output, Some(word));
                }
            }
        }
        if report.is_complete {
            report.answers.push(Question::State);
        }
        report
    }

    fn read_values(&mut self, about: &str, values: &Values) {
        self.read_state(values, about == "STATE");
        if about == "INFO1" {
            self.read_start(values);
        }
        for (name, value) in values {
            match (name.as_str(), value) {
                ("DeepSleep", Value::Object(_)) => self.is_going_to_sleep = true,
                ("StatusSTS", Value::Object(state)) => self.read_state(state, true),
                ("Status", Value::Object(status)) => self.read_status(status),
                ("StatusFWR", Value::Object(firmware)) => {
                    self.firmware = firmware.get("Version").and_then(filled);
                    self.answers.push(Question::Firmware);
                }
                ("StatusNET", Value::Object(network)) => {
                    let address = network.get("Mac").and_then(Value::as_str);
                    self.address = address.and_then(|address| address.parse().ok());
                    self.answers.push(Question::Address);
                }
                ("Info1", Value::Object(start)) => self.read_start(start),
                ("DeviceName", name) => {
                    self.device_name = setting(name);
                    self.answers.push(Question::DeviceName);
                }
                ("StateText1", word) => {
                    self.off_word = filled(word);
                    self.answers.push(Question::OffWord);
                }
                ("StateText2", word) => {
                    self.on_word = filled(word);
                    self.answers.push(Question::OnWord);
                }
                ("NAME", name) => {
                    self.template = filled(name);
                    self.answers.push(Question::Template);
                }
                (key, value) => {
                    if let Some(output) = Output::in_name(key, "FriendlyName") {
                        self.output_names
                            .extend(setting(value).map(|name| (output, name)));
                        self.answers.push(Question::OutputName(output));
                    }
                }
            }
        }
    }

    /// The states of outputs and of the light. A regular report has all of
    /// them in it, and says how long the device has been running.
    fn read_state(&mut self, values: &Values, is_regular_report: bool) {
        let outputs = values.iter().filter_map(|(name, value)| {
            let output = Output::in_name(name, "POWER")?;
            Some((output, word(value)))
        });
        self.outputs.extend(outputs);
        let light = LightReport::read(values);
        if !light.is_empty() {
            self.light = light;
        }
        if is_regular_report {
            self.is_complete = !self.outputs.is_empty() || values.contains_key("Uptime");
        }
    }

    /// What a device says about itself once, after it has started.
    fn read_start(&mut self, values: &Values) {
        self.model = values.get("Module").and_then(filled);
        self.firmware = values.get("Version").and_then(filled);
        if self.firmware.is_some() {
            self.answers.push(Question::Firmware);
        }
    }

    /// The answer to `Status`: the number of the module, and the friendly
    /// name of the first output or one for each.
    fn read_status(&mut self, status: &Values) {
        let module = status.get("Module").and_then(Value::as_u64);
        self.uses_template = module.map(|number| number == 0);
        self.answers.push(Question::Status);
        let names = match status.get("FriendlyName") {
            Some(Value::Array(names)) => names.as_slice(),
            Some(name) => std::slice::from_ref(name),
            None => &[],
        };
        for (number, name) in (1..=u8::MAX).zip(names) {
            if let (Some(output), Some(name)) = (Output::new(number), setting(name)) {
                self.output_names.insert(output, name);
            }
        }
    }
}

/// A setting that is not empty.
fn filled(value: &Value) -> Option<String> {
    setting(value).filter(|text| !text.is_empty())
}

/// The word for the state of an output. The documentation has texts, and
/// numbers that mean the same.
fn word(value: &Value) -> Option<String> {
    match value {
        Value::String(_) => filled(value),
        Value::Bool(_) | Value::Number(_) => Some(value.to_string()),
        _ => None,
    }
}
