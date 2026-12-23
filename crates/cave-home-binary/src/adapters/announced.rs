// SPDX-License-Identifier: Apache-2.0
//! `mqtt:`: devices and bridges that introduce themselves at the port for the
//! devices, in the format Home Assistant 2026.5.2 calls MQTT discovery
//! (<https://www.home-assistant.io/integrations/mqtt/#mqtt-discovery>). They need
//! no section: whatever signs in to the home and says what it is, is a part of it.
//!
//! Of what Home Assistant has had in that section two fields count, `discovery`
//! and `discovery_prefix`. The rest is about a connection that this home does not
//! need, and about things that do not introduce themselves.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section, all_of};
use cave_home_configuration::{Expected, Node, Value};
use cave_home_mqtt_discovery::{MqttDiscovery, Settings};

pub struct Announced;

const WHAT: &str = "your devices that introduce themselves";

/// What the topics of the announcements begin with for everybody who changes
/// nothing.
const USUAL_PREFIX: &str = "homeassistant";

/// What else can stand in the section: the connection to the devices
/// (`config_integration.py` of the integration), and each kind of thing.
const UNUSED: [&str; 41] = [
    "alarm_control_panel",
    "binary_sensor",
    "birth_message",
    "broker",
    "button",
    "camera",
    "certificate",
    "client_cert",
    "client_id",
    "client_key",
    "climate",
    "cover",
    "date",
    "datetime",
    "device_tracker",
    "event",
    "fan",
    "humidifier",
    "image",
    "keepalive",
    "lawn_mower",
    "light",
    "lock",
    "notify",
    "number",
    "password",
    "port",
    "protocol",
    "scene",
    "select",
    "sensor",
    "siren",
    "switch",
    "text",
    "time",
    "update",
    "username",
    "vacuum",
    "valve",
    "water_heater",
    "will_message",
];

impl Adapter for Announced {
    const NAME: &'static str = WHAT;
    type Settings = Settings;
    type Running = MqttDiscovery;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<Settings> {
        let written = reading.section("mqtt", settings);
        // A home without the section has them all the same.
        let (is_wanted, settings) = written.unwrap_or_else(|| (true, Settings::default()));
        is_wanted.then_some(settings)
    }

    async fn start(settings: &Settings, with: &With) -> Result<MqttDiscovery, NotNow> {
        let Some(devices) = &with.devices else {
            return Err(NotNow::Never(
                "this part of your home has no port for devices".to_owned(),
            ));
        };
        let later = |why: String| NotNow::Later(Some(why));
        let client = devices.client("discovery").await;
        let client = client.map_err(|error| later(error.to_string()))?;
        // It takes in everything that devices have ever said about themselves
        // before it returns: in a task of its own nothing in it can end the home.
        let (home, settings) = (with.home.clone(), settings.clone());
        let started = tokio::spawn(MqttDiscovery::start_with(client, home, settings)).await;
        let running = started.map_err(|_| {
            later("something they say about themselves is more than your home can read".to_owned())
        })?;
        running.map_err(|error| later(error.to_string()))
    }

    async fn stop(running: MqttDiscovery) {
        running.stop().await;
    }
}

/// Whether the home wants them, and where they say what they are.
fn settings(section: &Section<'_>) -> Option<(bool, Settings)> {
    let node = section.one()?;
    if let Value::List(things) = &node.value {
        // Home Assistant takes the things one after the other as well.
        if !things.is_empty() {
            section
                .found
                .note(&node.place, not_used("what stands in `mqtt`"));
        }
        return Some((true, Settings::default()));
    }
    let block = node.block(WHAT, section.found)?;
    let is_wanted = block.take("discovery", Node::to_bool).unwrap_or(true);
    let prefix = block.take("discovery_prefix", prefix);
    let unused: Vec<_> = UNUSED
        .into_iter()
        .filter_map(|name| block.field(name))
        .collect();
    if let Some(first) = unused.iter().map(|field| &field.place).min() {
        let names: Vec<String> = unused.iter().map(|field| field.name.clone()).collect();
        let names = format!("{} of `mqtt`", all_of(&names));
        section.found.note(first, not_used(&names));
    }
    block.finish();
    let prefix = prefix.unwrap_or_else(|| USUAL_PREFIX.to_owned());
    let settings = Settings {
        prefix,
        ..Settings::default()
    };
    Some((is_wanted, settings))
}

fn not_used(what: &str) -> String {
    format!(
        "{what} is not used: devices sign in to your home themselves, and are in it when they say \
         what they are"
    )
}

/// What the topics begin with: a word, or several with a slash between them.
fn prefix(node: &Node) -> Result<String, Expected> {
    let prefix = node.to_text()?.trim().trim_end_matches('/').to_owned();
    let is_one = !prefix.is_empty() && !prefix.contains(['+', '#', '\0']);
    let expected = Expected::Said("what your devices put in front, such as `homeassistant`");
    is_one.then_some(prefix).ok_or(expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Option<String>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = Announced::read(&mut reading, &HomeSettings::default());
        Ok((settings.map(|settings| settings.prefix), told(reading)))
    }

    #[test]
    fn they_are_in_the_home_unless_somebody_says_no() -> TestResult {
        for (text, expected) in [
            ("zone: []\n", Some("homeassistant")),
            ("mqtt:\n", Some("homeassistant")),
            ("mqtt: []\n", Some("homeassistant")),
            ("mqtt: {discovery: true}\n", Some("homeassistant")),
            ("mqtt: {discovery: false}\n", None),
            ("mqtt: {discovery: off, discovery_prefix: a}\n", None),
            ("mqtt: {discovery_prefix: house/new/}\n", Some("house/new")),
        ] {
            let (prefix, told) = read(text)?;
            assert_eq!(prefix.as_deref(), expected, "{text}");
            let told: Vec<&String> = told.iter().filter(|line| line.contains("mqtt")).collect();
            assert!(told.is_empty(), "{text}: {told:?}");
        }
        Ok(())
    }

    /// Somebody moves from Home Assistant.
    #[test]
    fn what_else_stands_there_is_told_in_one_sentence() -> TestResult {
        let end = "is not used: devices sign in to your home themselves, and are in it when they \
                   say what they are";
        let (prefix, told) = read(
            "mqtt:\n  broker: 192.0.2.9\n  username: a\n  password: b\n  sensor: [{name: x}]\n",
        )?;
        assert_eq!(prefix.as_deref(), Some("homeassistant"));
        let names = "`broker`, `password`, `sensor` and `username` of `mqtt`";
        assert_eq!(told, [format!("line 2: {names} {end}")]);
        let (prefix, told) = read("mqtt:\n  - sensor: {name: x}\n  - light: {name: y}\n")?;
        assert_eq!(prefix.as_deref(), Some("homeassistant"));
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains("what stands in `mqtt` is not used"),
            "{told:?}"
        );
        Ok(())
    }

    /// Without the section they are in the home, and so they are with one that
    /// cannot be used.
    #[test]
    fn a_mistake_is_told() -> TestResult {
        for (text, about) in [
            ("mqtt: {discovery: maybe}\n", "`discovery`"),
            ("mqtt: {discovery_prefix: a/#}\n", "`discovery_prefix`"),
            ("mqtt: {discovery_prefix: \"/\"}\n", "`discovery_prefix`"),
            ("mqtt: {discover: false}\n", "did you mean `discovery`"),
            ("mqtt: yes\n", "your devices that introduce themselves"),
        ] {
            let (prefix, told) = read(text)?;
            assert_eq!(prefix.as_deref(), Some("homeassistant"), "{text}");
            assert!(told.iter().any(|line| line.contains(about)), "{told:?}");
        }
        Ok(())
    }
}
