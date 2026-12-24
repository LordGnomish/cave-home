// SPDX-License-Identifier: Apache-2.0
//! What the things of a device are called, and how they are told apart for
//! ever.
//!
//! The unique id is `<address>-<kind>-<object id>`, with `@<device>` behind it
//! for a device behind this one (version 1 of `build_device_unique_id` in
//! `model.py` of `aioesphomeapi`).
//! The name begins with that of the device (`has_entity_name`), and the hub
//! makes the entity id out of it.

use super::{Kind, Listed};
use crate::adapter::PLATFORM;
use crate::adapter::mac::MacAddress;
use crate::messages::DeviceInfoResponse;
use cave_home_hub::{DeviceInfo, NewEntity};

/// How many characters of a text are kept. No device is built with a longer
/// name (`api.proto`).
const LONGEST: usize = 120;

/// The manufacturer when the device does not say one.
const MANUFACTURER: &str = "espressif";

/// `text` as one short line: without line breaks and other characters that are
/// no text. `None` if nothing is left.
fn one_line(text: &str) -> Option<String> {
    let text = text.replace(char::is_control, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words.join(" ").chars().take(LONGEST).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

/// Which device it is.
#[derive(Clone, Copy)]
pub struct Identity {
    /// Its own address.
    pub mac: MacAddress,
    /// The one that the home knows it by: its own, or that of the device it
    /// stands in for.
    pub known_as: MacAddress,
}

/// `listed` for the home, when it belongs to the device `info`, which is `who`.
pub fn describe(listed: &Listed, info: &DeviceInfoResponse, who: Identity) -> NewEntity {
    let Identity { mac, known_as } = who;
    let kind = Kind::of(listed);
    let object_id = if listed.object_id().is_empty() {
        object_id(name_for_object_id(listed, info, mac))
    } else {
        listed.object_id().to_owned()
    };
    let mut unique_id = format!("{known_as}-{}-{object_id}", kind.name());
    if listed.device_id() != 0 {
        unique_id = format!("{unique_id}@{}", listed.device_id());
    }
    let device = device(listed.device_id(), info, who);
    let name = [device.name.as_deref(), one_line(listed.name()).as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    NewEntity {
        platform: PLATFORM.to_owned(),
        unique_id,
        domain: kind.domain().to_owned(),
        name,
        device: Some(device),
    }
}

/// The unique id of `listed` when another thing of the device `who` has the one
/// it would have: with its whole name, so that no letter is lost. Home Assistant
/// gives it to every thing (version 3 in `build_unique_id`, `model.py`); here
/// what a home knows keeps the id it has.
pub fn unique_id_apart(listed: &Listed, who: Identity) -> String {
    let kind = Kind::of(listed).name();
    let name = one_line(listed.name()).unwrap_or_default();
    format!("{}/{}/{kind}/{name}", who.known_as, listed.device_id())
}

/// Whether the home has known `listed`, which is `entity` there, by the name
/// `before`. The device may have had another name then, and that stands in front.
pub fn is_called(listed: &Listed, entity: &NewEntity, before: &str) -> bool {
    let name = one_line(listed.name());
    name.map_or(entity.name == before, |name| before.ends_with(&name))
}

/// The name of a device that has none for people: `garage_door` is
/// `Garage Door` (`friendly_name` in `entry_data.py`).
fn title(name: &str) -> String {
    let mut is_inside = false;
    let mut title = String::new();
    for sign in name.chars() {
        if is_inside {
            title.extend(sign.to_lowercase());
        } else {
            title.extend(sign.to_uppercase());
        }
        is_inside = sign.is_alphabetic();
    }
    title.replace('_', " ")
}

/// The device itself with 0, or the one behind it that has this number
/// (`_async_setup_device_registry` in `manager.py`).
///
/// Other than there, the device itself has an identifier as well, so that
/// those behind it can name it.
fn device(id: u32, info: &DeviceInfoResponse, who: Identity) -> DeviceInfo {
    let name = one_line(&info.friendly_name).or_else(|| one_line(&title(&info.name)));
    let mut project = info.project_name.split('.');
    let (manufacturer, model, software) = if info.project_name.is_empty() {
        let software = if info.compilation_time.is_empty() {
            info.esphome_version.clone()
        } else {
            format!("{} ({})", info.esphome_version, info.compilation_time)
        };
        (&*info.manufacturer, &*info.model, software)
    } else {
        let (maker, model) = (project.next(), project.next());
        let software = format!(
            "{} (ESPHome {})",
            info.project_version, info.esphome_version
        );
        (
            maker.unwrap_or_default(),
            model.unwrap_or(&info.model),
            software,
        )
    };
    let common = DeviceInfo {
        manufacturer: one_line(manufacturer).or_else(|| Some(MANUFACTURER.to_owned())),
        model: one_line(model),
        sw_version: one_line(&software),
        ..DeviceInfo::default()
    };
    let identifier = (PLATFORM.to_owned(), who.known_as.to_string());
    if id == 0 {
        let area = info.area.as_ref().and_then(|area| one_line(&area.name));
        return DeviceInfo {
            identifiers: vec![identifier],
            // In small letters, as Home Assistant has them (`format_mac`,
            // `helpers/device_registry.py`): another family may know the
            // device by the same address.
            connections: vec![("mac".to_owned(), who.mac.to_string().to_ascii_lowercase())],
            name,
            suggested_area: area.or_else(|| one_line(&info.suggested_area)),
            ..common
        };
    }
    let behind = info.devices.iter().find(|device| device.device_id == id);
    let area = behind.and_then(|device| {
        let mut areas = info.area.iter().chain(&info.areas);
        areas.find(|area| area.area_id == device.area_id)
    });
    DeviceInfo {
        identifiers: vec![(PLATFORM.to_owned(), format!("{}_{id}", who.known_as))],
        name: behind.and_then(|device| one_line(&device.name)).or(name),
        via_device: Some(identifier),
        suggested_area: area.and_then(|area| one_line(&area.name)),
        ..common
    }
}

/// `name` in the letters an object id has (`compute_object_id` in
/// `object_id.py` of `aioesphomeapi`).
fn object_id(name: &str) -> String {
    let sign = |sign: char| match sign.to_ascii_lowercase() {
        sign @ ('a'..='z' | '0'..='9' | '_' | '-') => sign,
        _ => '_',
    };
    name.chars().map(sign).collect()
}

/// What the object id of `listed` is made of when the device leaves it out,
/// which it does since version 1.14 (`_get_name_for_object_id`).
fn name_for_object_id<'a>(
    listed: &'a Listed,
    info: &'a DeviceInfoResponse,
    mac: MacAddress,
) -> &'a str {
    if !listed.name().is_empty() {
        return listed.name();
    }
    if listed.device_id() != 0 {
        let mut devices = info.devices.iter();
        if let Some(behind) = devices.find(|device| device.device_id == listed.device_id()) {
            return &behind.name;
        }
    }
    if !info.friendly_name.is_empty() {
        return &info.friendly_name;
    }
    // A device that puts the end of its address behind its name has nothing
    // here. It has always been that way, so it stays.
    let digits = mac.to_string().replace(':', "").to_ascii_lowercase();
    let suffix = format!("-{}", digits.get(6..).unwrap_or_default());
    if info.name.ends_with(&suffix) {
        ""
    } else {
        &info.name
    }
}
