// SPDX-License-Identifier: Apache-2.0
//! A device as the documentation describes it: what it says after a start,
//! and what it answers.

use cave_home_tasmota::Outgoing;
use std::fmt::Write;

/// A message as (topic, payload).
pub type Message = (String, String);

pub struct Tasmota {
    pub topic: &'static str,
    pub address: &'static str,
    pub device_name: &'static str,
    pub output_names: Vec<&'static str>,
    pub outputs: Vec<bool>,
    /// Brightness, and more values as the device writes them. Empty for a
    /// device that is no light.
    pub light: Vec<(&'static str, String)>,
    /// Whether it hears commands. It says `Online` before it does.
    pub is_subscribed: bool,
}

impl Tasmota {
    fn says(&self, prefix: &str, name: &str, payload: impl Into<String>) -> Message {
        (format!("{prefix}/{}/{name}", self.topic), payload.into())
    }

    /// `POWER`, or `POWER1` and so on for a device with several outputs.
    fn power_key(&self, index: usize) -> String {
        if self.outputs.len() == 1 {
            "POWER".to_owned()
        } else {
            format!("POWER{}", index + 1)
        }
    }

    fn state(&self) -> String {
        let mut values = r#""Time":"2026-12-23T18:00:00","Uptime":"0T00:05:00""#.to_owned();
        for (index, is_on) in self.outputs.iter().enumerate() {
            let _ = write!(values, r#","{}":"{}""#, self.power_key(index), word(*is_on));
        }
        for (name, value) in &self.light {
            let _ = write!(values, r#","{name}":{value}"#);
        }
        format!("{{{values}}}")
    }

    /// The regular report.
    pub fn reports(&self) -> Message {
        self.says("tele", "STATE", self.state())
    }

    /// The first message after it has connected (pages AWS-IoT and `DeepSleep`).
    pub fn comes_online(&mut self) -> Message {
        self.is_subscribed = false;
        self.says("tele", "LWT", "Online")
    }

    /// What it says about an output that has changed. MQTT, "Command flow".
    fn power(&self, index: usize) -> Vec<Message> {
        let key = self.power_key(index);
        let state = word(self.outputs[index]);
        vec![
            self.says("stat", "RESULT", format!(r#"{{"{key}":"{state}"}}"#)),
            self.says("stat", &key, state),
        ]
    }

    /// Somebody presses the button of this output. Buttons-and-Switches: it
    /// says the new state and nothing about the button.
    pub fn button_is_pressed(&mut self, index: usize) -> Vec<Message> {
        self.outputs[index] = !self.outputs[index];
        self.power(index)
    }

    /// What it says to a command, nothing if it does not hear it.
    pub fn answers(&mut self, command: &Outgoing) -> Vec<Message> {
        let name = command
            .topic
            .strip_prefix(&format!("cmnd/{}/", self.topic))
            .filter(|_| self.is_subscribed);
        let Some(name) = name.map(str::to_ascii_uppercase) else {
            return Vec::new();
        };
        let result = |text: String| vec![self.says("stat", "RESULT", text)];
        match (name.as_str(), command.payload.as_str()) {
            ("STATUS", "") => vec![self.says(
                "stat",
                "STATUS",
                format!(
                    r#"{{"Status":{{"Module":1,"FriendlyName":"{}","Topic":"{}","Power":0}}}}"#,
                    self.output_names[0], self.topic
                ),
            )],
            ("STATUS", "2") => vec![self.says(
                "stat",
                "STATUS2",
                r#"{"StatusFWR":{"Version":"9.0.0.2(sonoff)"}}"#,
            )],
            ("STATUS", "5") => vec![self.says(
                "stat",
                "STATUS5",
                format!(
                    r#"{{"StatusNET":{{"IPAddress":"192.0.2.10","Mac":"{}"}}}}"#,
                    self.address
                ),
            )],
            ("STATUS", "11") => vec![self.says(
                "stat",
                "STATUS11",
                format!(r#"{{"StatusSTS":{}}}"#, self.state()),
            )],
            ("DEVICENAME", "") => result(format!(r#"{{"DeviceName":"{}"}}"#, self.device_name)),
            (name, payload) => {
                if let Some(index) = index(name, "FRIENDLYNAME") {
                    let friendly_name = self.output_names[index];
                    return result(format!(
                        r#"{{"FriendlyName{}":"{friendly_name}"}}"#,
                        index + 1
                    ));
                }
                if let Some(index) = index(name, "POWER") {
                    self.outputs[index] = match payload {
                        "0" => false,
                        "1" => true,
                        _ => !self.outputs[index],
                    };
                    return self.power(index);
                }
                self.sets_a_light_value(name, payload)
            }
        }
    }

    /// Lights, "Disable Auto Power On": a light goes on with every value that
    /// is set, and off at brightness 0. Its output is the last one.
    fn sets_a_light_value(&mut self, name: &str, payload: &str) -> Vec<Message> {
        let new: Vec<(&'static str, String)> = match name {
            "DIMMER" => vec![("Dimmer", payload.to_owned())],
            "CT" => vec![
                ("CT", payload.to_owned()),
                ("Color", r#""00000080FF""#.to_owned()),
            ],
            "HSBCOLOR" => vec![
                ("HSBColor", format!(r#""{payload}""#)),
                ("Color", r#""0080FF0000""#.to_owned()),
                (
                    "Dimmer",
                    payload.rsplit(',').next().unwrap_or("0").to_owned(),
                ),
            ],
            _ => Vec::new(),
        };
        for (name, value) in new {
            self.light.retain(|(known, _)| *known != name);
            self.light.push((name, value));
        }
        let is_on = self
            .light
            .iter()
            .any(|(name, value)| *name == "Dimmer" && value != "0");
        if let Some(output) = self.outputs.last_mut() {
            *output = is_on;
        }
        vec![self.says("stat", "RESULT", self.state())]
    }
}

const fn word(is_on: bool) -> &'static str {
    if is_on { "ON" } else { "OFF" }
}

/// The index in `name`: `POWER2` has 1.
fn index(name: &str, what: &str) -> Option<usize> {
    let number: usize = name.strip_prefix(what)?.parse().ok()?;
    number.checked_sub(1)
}
