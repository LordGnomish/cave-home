// SPDX-License-Identifier: Apache-2.0
//! Devices that somebody has: what they have said about themselves
//! (`tests/recordings`), in the home, next to what Home Assistant 2026.12.3 shows
//! for the same recordings.

use crate::modern::{Model, Modern};
use crate::support::{Hub, TestError, TestResult};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

const PASSWORD: &str = "an example";

fn read(folder: &str, name: &str) -> Result<Value, TestError> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recordings/home-assistant")
        .join(folder)
        .join(format!("{name}.json"));
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

/// What a device says when it is asked for what somebody has added to it
/// (`Shelly.GetComponents`): everything with a number from 200 on.
fn is_added(key: &str) -> bool {
    let number = key
        .split_once(':')
        .and_then(|(_, number)| number.parse::<u32>().ok());
    number.is_some_and(|number| number >= 200)
}

fn recorded(name: &str) -> Result<Model, TestError> {
    let mut said = read("devices", name)?;
    let mut components = Vec::new();
    let mut part = |name: &str| -> Result<Map<String, Value>, TestError> {
        Ok(said[name]
            .as_object_mut()
            .map(std::mem::take)
            .ok_or("it does not say that")?)
    };
    let (mut config, mut status) = (part("config")?, part("status")?);
    let added: Vec<String> = status.keys().filter(|key| is_added(key)).cloned().collect();
    for key in added {
        components.push(json!({
            "key": key, "config": config.remove(&key), "status": status.remove(&key),
        }));
    }
    let mut model = Model::new("example", "EXAMPLE", "00005E005301");
    model.info = said["shelly"].take();
    // What it is was not recorded.
    let is_locked = model.info["auth_en"] == json!(true);
    model.password = is_locked.then(|| PASSWORD.to_owned());
    model.config = config.into();
    model.status = status.into();
    model.components = components;
    Ok(model)
}

/// The devices of the recordings.
const DEVICES: [&str; 10] = [
    "2pm_gen3",
    "2pm_gen3_cover",
    "cury_gen4",
    "duo_bulb_gen3",
    "ev_charger_gen4",
    "power_strip_gen4",
    "presence_gen4",
    "pro1cb_gen2",
    "pro_3em",
    "wall_display_xl",
];

/// How the unique ids begin or end of what Home Assistant shows and this home
/// does not (`parity.manifest.toml`).
const NOT_HERE: [&str; 45] = [
    // About the device itself. Most of it is hidden there.
    "cloud",
    "reboot",
    "fwupdate_beta",
    "sys-restart",
    "uptime",
    "rssi",
    "sys-last_seen",
    "_source",
    "-temperature",
    "temperature_light",
    "temperature_cct",
    "temperature_rgb",
    "temperature_rgbw",
    "device-deviceTemp",
    "freq",
    "freq_em1",
    "freq_pm1",
    "consumed_energy_switch",
    "consumed_energy_pm1",
    "_in_locked",
    "powerstrip_ui-powerstrip_ui_led_mode",
    // How something is set up, and what is pressed once in a while.
    "calibrate",
    "external_temperature",
    "blutrv_fwupdate",
    "mute",
    "sensor_0-motionActive",
    "self_test",
    "sensor_0-selfTest",
    "sensor_0-sensorOp",
    // A thermostat says how warm it is.
    "sensor_0-temp",
    // Whole kinds of devices, or parts of them.
    "cury:0",
    "media-media",
    "turn_off_screen",
    "turn_on_screen",
    "valve_0-valve",
    "ledstrip_background",
    "ledstrip_intensity",
    "ledstrip_speed",
    "ledstrip_palette",
    "ledstrip_reverse",
    "ledstrip_next_effect",
    "camera_privacy",
    "storage_fs_free",
    "ir-infrared_emitter",
    // What the maker of the charger for cars has made.
    "service:0",
];

/// The same for what it does not show of the charger for cars, by number.
const OF_THE_CHARGER: [&str; 4] = ["boolean:200", "enum:200", "number:20", "object:200"];

/// Whether this home leaves out what has `key` at the end of its unique id there.
pub fn is_left_out(key: &str) -> bool {
    let is_it = |part: &&str| key.starts_with(part) || key.ends_with(part);
    NOT_HERE.iter().any(is_it)
}

/// `shown` in the form that both have: without the name, which begins with that of
/// the device, and what is `null`.
pub fn alike(key: &str, mut shown: Value) -> Value {
    if let Some(attributes) = shown["attributes"].as_object_mut() {
        attributes.retain(|name, value| name != "friendly_name" && !value.is_null());
        // The order of what a button tells means nothing.
        if let Some(Value::Array(types)) = attributes.get_mut("event_types") {
            types.sort_by_key(ToString::to_string);
        }
        for name in ["installed_version", "latest_version"] {
            // The first generation has a day and a letter around it, which say
            // nothing to a household.
            if let Some(Value::String(version)) = attributes.get_mut(name) {
                let short = version.split_once("/v").map(|(_, version)| version);
                let short = short.and_then(|version| version.split('-').next());
                if let Some(short) = short.map(str::to_owned) {
                    *version = short;
                }
            }
        }
        if ["sys-fwupdate", "fwupdate"].contains(&key) {
            // The Shelly app brings an update, and not the home.
            for name in [
                "auto_update",
                "display_precision",
                "entity_picture",
                "release_url",
                "supported_features",
            ] {
                attributes.remove(name);
            }
        }
    }
    shown
}

/// Every entity of a device is what it is in Home Assistant, with the same end of
/// its unique id. What is only there is known by name.
#[tokio::test]
async fn a_device_is_as_home_assistant_shows_it() -> TestResult {
    for name in DEVICES {
        let device = Modern::plug_in(recorded(name)?).await?;
        let hub = Hub::with(vec![device.told()?])?;
        let own = |hub: &Hub| {
            let entities = hub.home.entities().list().into_iter();
            entities.map(|entity| (entity.entity_id, entity.unique_id))
        };
        // It is the last one, and there for each device.
        hub.until("the device is there", |hub| {
            own(hub).any(|(id, own)| own.ends_with("-sys-fwupdate") && hub.state(&id).is_some())
        })
        .await?;
        let Value::Object(mut expected) = read("shown", name)? else {
            return Err("nothing is shown".into());
        };
        for (entity_id, unique_id) in own(&hub) {
            let (_, key) = unique_id.split_once('-').ok_or("no device")?;
            let ours = json!({
                "state": hub.state(&entity_id), "attributes": hub.attributes(&entity_id),
            });
            let theirs = expected.remove(key);
            let theirs = theirs.ok_or_else(|| format!("{name} {key}: only here"))?;
            assert_eq!(alike(key, ours), alike(key, theirs), "{name} {key}");
        }
        for key in expected.keys() {
            let is_of_charger = name == "ev_charger_gen4"
                && OF_THE_CHARGER.iter().any(|part| key.starts_with(part));
            assert!(is_left_out(key) || is_of_charger, "{name} {key}");
        }
        hub.stop().await?;
    }
    Ok(())
}

/// An order for a strip with a password, and one for a blind that does not know
/// how far it is open.
#[tokio::test]
async fn a_strip_and_a_blind_do_what_they_are_told() -> TestResult {
    for (name, service, method, expected) in [
        (
            "power_strip_gen4",
            "switch.turn_off",
            "Switch.Set",
            json!({"id": 0, "on": false}),
        ),
        (
            "2pm_gen3_cover",
            "cover.open_cover",
            "Cover.Open",
            json!({"id": 0}),
        ),
    ] {
        let device = Modern::plug_in(recorded(name)?).await?;
        let hub = Hub::with(vec![device.told()?])?;
        let first = |hub: &Hub| {
            let entities = hub.home.entities().list().into_iter();
            let mut first = entities.filter(|entity| entity.unique_id.ends_with(":0"));
            let id = first.next()?.entity_id;
            hub.state(&id).is_some().then_some(id)
        };
        hub.until("the device is there", |hub| first(hub).is_some())
            .await?;
        let id = first(&hub).ok_or("it is not there")?;
        hub.call(service, &id, json!({})).await?;
        assert_eq!(device.asked_for(method), [expected], "{name}");
        hub.stop().await?;
    }
    Ok(())
}
