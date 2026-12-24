// SPDX-License-Identifier: Apache-2.0
//! What the devices of a home are called in its rules.
//!
//! A rule names a device by an id, `light.reading_lamp`. The home makes that up
//! when the device comes for the first time, and it stays, whatever a person
//! calls the device later. [`list`] shows both.
//!
//! It reads the file the home core keeps
//! ([`FILE_NAME`](cave_home_hub::FILE_NAME)) and nothing else, because a home
//! that runs has its folder for itself. That file is there in full at every
//! moment, and up to date a second after something has changed.

use crate::log::one_line;
use cave_home_hub::{FILE_NAME, FILE_VERSION, HomeError};
use serde_json::Value;
use std::collections::HashMap;
use std::fmt::Write;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// What `cave-home devices` says about the home with its data in `data_dir`.
///
/// # Errors
/// The file cannot be used, as a sentence for the person at the hub.
pub fn list(data_dir: &Path) -> Result<String, String> {
    let path = data_dir.join(FILE_NAME);
    let content = match fs::read(&path) {
        Ok(content) => content,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(nothing_yet(&path));
        }
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            return Err(format!(
                "the names of your devices in `{}` are for the user your home runs as: put \
                 `sudo` in front of this command",
                path.display()
            ));
        }
        Err(reason) => return Err(HomeError::Unreadable { path, reason }.to_string()),
    };
    let known: Value = match serde_json::from_slice(&content) {
        Ok(known) => known,
        Err(error) => return Err(HomeError::damaged(path, &content, &error).to_string()),
    };
    match known.get("version").and_then(Value::as_u64) {
        Some(version) if version > FILE_VERSION => {
            return Err(HomeError::Newer { path }.to_string());
        }
        _ => {}
    }
    let Some(devices) = devices(&known) else {
        return Err(HomeError::Damaged { path, line: None }.to_string());
    };
    // A home begins with what it says about its copies, and still waits for its
    // first device.
    if devices.iter().all(|device| device.is_the_home) {
        return Ok(nothing_yet(&path));
    }
    let width = devices.iter().map(|device| device.id.len()).max();
    let width = width.unwrap_or_default();
    let mut said =
        String::from("What your devices are called in a rule, and on the page of your home:\n");
    for Device { id, name, room, .. } in devices {
        let room = room.map_or_else(String::new, |room| format!(", {room}"));
        // Writing to a text does not fail.
        let _ = write!(said, "\n  {id:width$}   {name}{room}");
    }
    Ok(said)
}

fn nothing_yet(path: &Path) -> String {
    format!(
        "your home does not know a device yet: there is none in {} — `cave-home help run` says \
         how the first one gets in",
        path.display()
    )
}

/// One line of the list.
struct Device {
    id: String,
    name: String,
    room: Option<String>,
    /// Whether it is about the home itself.
    is_the_home: bool,
}

/// What `known` says about devices, in the order of their ids. `None` if it is
/// not what a home core saves.
fn devices(known: &Value) -> Option<Vec<Device>> {
    let mut rooms = HashMap::new();
    for room in known.get("rooms")?.as_array()? {
        rooms.insert(text(room, "id")?, text(room, "name")?);
    }
    let mut devices = Vec::new();
    for device in known.get("devices")?.as_array()? {
        for entity in device.get("entities")?.as_array()? {
            devices.push(line(entity, text(device, "room"), &rooms)?);
        }
    }
    for entity in known.get("entities")?.as_array()? {
        devices.push(line(entity, None, &rooms)?);
    }
    devices.sort_by(|one, other| one.id.cmp(&other.id));
    Some(devices)
}

/// The line about `entity`, which is in the room of its device unless it has
/// one of its own.
fn line(entity: &Value, room: Option<&str>, rooms: &HashMap<&str, &str>) -> Option<Device> {
    let name = text(entity, "given_name").or_else(|| text(entity, "name"))?;
    let room = text(entity, "room").or(room);
    let short = |name: &str| one_line(name, 60);
    Some(Device {
        id: text(entity, "entity_id")?.to_owned(),
        name: short(name),
        room: room
            .and_then(|room| rooms.get(room))
            .map(|room| short(room)),
        is_the_home: text(entity, "platform") == Some(cave_home_backup::PLATFORM),
    })
}

fn text<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value.get(name)?.as_str()
}
