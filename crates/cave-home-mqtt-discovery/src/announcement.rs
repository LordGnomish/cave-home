// SPDX-License-Identifier: Apache-2.0
//! An announcement: where it was made and what it says
//! (`components/mqtt/discovery.py`).

use crate::abbreviations;
use crate::entity::{check_origin, device};
use crate::fields::{Fields, Problem, needed};
use crate::text;
use serde_json::{Map, Value};

/// The most bytes an announcement can have, and the most one of a thing. One
/// for a device with all its parts holds several of those.
pub const MAX_DEVICE_ANNOUNCEMENT: usize = 256 * 1024;
pub const MAX_ANNOUNCEMENT: usize = 32 * 1024;

/// The most bytes of the text that `~` stands for.
const MAX_BASE: usize = 1024;

/// The component of an announcement for a device with several parts.
const DEVICE: &str = "device";

/// The kinds of things that Home Assistant takes announcements for. The hub
/// listens to all of them, so that it can say which one is not shown.
pub const COMPONENTS: [&str; 32] = [
    "alarm_control_panel",
    "binary_sensor",
    "button",
    "camera",
    "climate",
    "cover",
    "date",
    "datetime",
    "device_automation",
    "device_tracker",
    "event",
    "fan",
    "humidifier",
    "image",
    "infrared",
    "lawn_mower",
    "light",
    "lock",
    "notify",
    "number",
    "scene",
    "select",
    "sensor",
    "siren",
    "switch",
    "tag",
    "text",
    "time",
    "update",
    "vacuum",
    "valve",
    "water_heater",
];

/// Those that need no id of their own as a part of a device.
const WITHOUT_ID: [&str; 2] = ["device_automation", "tag"];

/// What the parts of a device can have in common (`SHARED_OPTIONS`).
const SHARED: [&str; 11] = [
    "availability",
    "availability_mode",
    "availability_template",
    "availability_topic",
    "command_topic",
    "encoding",
    "message_expiry_interval",
    "payload_available",
    "payload_not_available",
    "state_topic",
    "qos",
];

/// The topics announcements are made on.
pub fn filters(prefix: &str) -> impl Iterator<Item = String> {
    COMPONENTS
        .into_iter()
        .chain([DEVICE])
        .flat_map(move |component| {
            [
                format!("{prefix}/{component}/+/config"),
                format!("{prefix}/{component}/+/+/config"),
            ]
        })
}

/// Where an announcement was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place<'t> {
    component: &'t str,
    node: Option<&'t str>,
    object: &'t str,
}

impl<'t> Place<'t> {
    /// The place `topic` is, `None` if nothing is announced there.
    pub fn read(prefix: &str, topic: &'t str) -> Option<Self> {
        let rest = topic.strip_prefix(prefix)?.strip_prefix('/')?;
        let rest = rest.strip_suffix("/config")?;
        let (component, rest) = rest.split_once('/')?;
        let (node, object) = match rest.split_once('/') {
            Some((node, object)) => (Some(node), object),
            None => (None, rest),
        };
        (COMPONENTS.contains(&component) || component == DEVICE).then_some(Self {
            component,
            node,
            object,
        })
    }

    /// Whether it has only the signs a place can have.
    fn is_plain(self) -> bool {
        let is_plain = |name: &str| {
            let is_sign = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
            !name.is_empty() && name.bytes().all(is_sign)
        };
        is_plain(self.object) && self.node.is_none_or(is_plain)
    }
}

/// What tells one announced thing from all others: its component, and its
/// place below that.
pub type Id = (&'static str, String);

/// What an announcement says about one thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub id: Id,
    /// The name of the part in its device, for the log.
    pub name: Option<String>,
    pub says: Says,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Says {
    /// This is what it is.
    Is(Map<String, Value>),
    /// It is gone.
    Gone,
}

/// What was announced at one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Announcement {
    /// Everything that was announced here is gone.
    Gone,
    /// The same will be announced in another place, and nothing here counts
    /// any more.
    Moves,
    Parts(Vec<Part>),
}

/// Read what was announced at `place`.
///
/// # Errors
/// Nothing of it can be used.
pub fn read(place: Place<'_>, payload: &str) -> Result<Announcement, Problem> {
    if !place.is_plain() {
        return Err(Problem::NotReadable);
    }
    if payload.is_empty() {
        return Ok(Announcement::Gone);
    }
    let is_device = place.component == DEVICE;
    let most = if is_device {
        MAX_DEVICE_ANNOUNCEMENT
    } else {
        MAX_ANNOUNCEMENT
    };
    if payload.len() > most {
        return Err(Problem::TooLong);
    }
    let Ok(Value::Object(mut says)) = serde_json::from_str(payload) else {
        return Err(Problem::NotReadable);
    };
    abbreviations::write_out(&mut says);
    if let Some(moves) = says.get("migrate_discovery") {
        return if *moves == Value::Bool(true) && says.len() == 1 {
            Ok(Announcement::Moves)
        } else {
            Err(Problem::Value("migrate_discovery"))
        };
    }
    if is_device {
        return parts(place, says).map(Announcement::Parts);
    }
    let component = component(place.component).ok_or(Problem::Kind)?;
    let node = place
        .node
        .map(|node| format!("{node} "))
        .unwrap_or_default();
    let id = format!("{node}{}", place.object);
    let says = if says.is_empty() {
        Says::Gone
    } else {
        put_base(&mut says)?;
        Says::Is(says)
    };
    Ok(Announcement::Parts(vec![Part {
        id: (component, id),
        name: None,
        says,
    }]))
}

fn component(name: &str) -> Option<&'static str> {
    COMPONENTS.into_iter().find(|component| *component == name)
}

/// The parts of a device and of the devices in it, each with what all of them
/// have in common.
fn parts(place: Place<'_>, mut says: Map<String, Value>) -> Result<Vec<Part>, Problem> {
    let fields = Fields(&says);
    let of_device = needed("device", fields.fields("device")?)?;
    let whole = device(of_device)?;
    check_origin(needed("origin", fields.fields("origin")?)?)?;
    let known = ["device", "origin", "components", "child_devices"];
    if says
        .keys()
        .any(|name| !known.contains(&&**name) && !SHARED.contains(&&**name))
    {
        return Err(Problem::OnlyForParts);
    }
    let own = says.remove("components");
    let devices = says.remove("child_devices");
    if own.is_none() && devices.is_none() {
        return Err(Problem::Missing("components"));
    }
    let mut parts = Vec::new();
    if let Some(own) = own {
        add_parts(place, &says, own, &mut parts)?;
    }
    let devices = match devices {
        None => Vec::new(),
        Some(Value::Array(devices)) => devices,
        Some(_) => return Err(Problem::Value("child_devices")),
    };
    let mut names: Vec<String> = whole
        .identifiers
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    for within in devices {
        let Value::Object(mut within) = within else {
            return Err(Problem::Value("child_devices"));
        };
        let own = needed("components", within.remove("components"))?;
        let is_known = |name: &String| ["identifiers", "name"].contains(&&**name);
        if !within.keys().all(is_known) {
            return Err(Problem::Value("child_devices"));
        }
        for name in needed("identifiers", Fields(&within).texts("identifiers")?)? {
            if names.contains(&name) {
                return Err(Problem::Value("child_devices"));
            }
            names.push(name);
        }
        let before = parts.len();
        let mut says = says.clone();
        if let Some(Value::Object(device)) = says.get_mut("device") {
            device.insert("child_device".to_owned(), Value::Object(within));
        }
        add_parts(place, &says, own, &mut parts)?;
        let is_thing = |part: &Part| !WITHOUT_ID.contains(&part.id.0);
        if !parts[before..].iter().all(is_thing) {
            return Err(Problem::Value("platform"));
        }
    }
    Ok(parts)
}

/// Read `components`, and add each with what `says` has for all of them.
fn add_parts(
    place: Place<'_>,
    says: &Map<String, Value>,
    components: Value,
    parts: &mut Vec<Part>,
) -> Result<(), Problem> {
    let Value::Object(components) = components else {
        return Err(Problem::Value("components"));
    };
    let node = place
        .node
        .map(|node| format!("{node} "))
        .unwrap_or_default();
    for (name, part) in components {
        if parts.iter().any(|known| known.name.as_ref() == Some(&name)) {
            return Err(Problem::Value("components"));
        }
        let Value::Object(mut part) = part else {
            return Err(Problem::Value("components"));
        };
        let platform = part.remove("platform");
        let platform = needed("platform", platform.as_ref().and_then(Value::as_str))?;
        let platform = component(platform).ok_or(Problem::Value("platform"))?;
        let has_id = part.get("unique_id").and_then(text::json).is_some();
        if !part.is_empty() && !has_id && !WITHOUT_ID.contains(&platform) {
            return Err(Problem::Missing("unique_id"));
        }
        let id = format!("{} {node}{name}", place.object);
        let says = if part.is_empty() {
            Says::Gone
        } else {
            for shared in ["device", "origin"].into_iter().chain(SHARED) {
                let is_own = part.contains_key(shared) && SHARED.contains(&shared);
                if let Some(value) = says.get(shared).filter(|_| !is_own) {
                    part.insert(shared.to_owned(), value.clone());
                }
            }
            put_base(&mut part)?;
            Says::Is(part)
        };
        parts.push(Part {
            id: (platform, id),
            name: Some(name),
            says,
        });
    }
    Ok(())
}

/// Put what `~` stands for in its place, at the beginning or the end of every
/// topic.
fn put_base(says: &mut Map<String, Value>) -> Result<(), Problem> {
    let Some(base) = says.remove("~") else {
        return Ok(());
    };
    let base = text::json(&base).filter(|base| base.len() <= MAX_BASE);
    let base = base.ok_or(Problem::Value("~"))?;
    let put = |value: &mut Value| {
        let Value::String(topic) = value else {
            return;
        };
        if let Some(rest) = topic.strip_prefix('~') {
            *topic = format!("{base}{rest}");
        } else if let Some(rest) = topic.strip_suffix('~') {
            *topic = format!("{rest}{base}");
        }
    };
    for (name, value) in says.iter_mut() {
        if name.ends_with("topic") {
            put(value);
        }
    }
    let entries = match says.get_mut("availability") {
        Some(Value::Array(entries)) => entries.iter_mut().collect(),
        Some(entry) => vec![entry],
        None => Vec::new(),
    };
    for entry in entries {
        if let Some(topic) = entry.get_mut("topic") {
            put(topic);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn place(topic: &str) -> Option<Place<'_>> {
        Place::read("homeassistant", topic)
    }

    #[test]
    fn a_place_is_a_kind_and_one_or_two_names() {
        let two = place("homeassistant/switch/hall/plug-1/config");
        let two = two.map(|place| (place.component, place.node, place.object));
        assert_eq!(two, Some(("switch", Some("hall"), "plug-1")));
        let one = place("homeassistant/device/hall/config");
        let one = one.map(|place| (place.component, place.node, place.object));
        assert_eq!(one, Some(("device", None, "hall")));
        for topic in [
            "homeassistant/switch/config",
            "homeassistant/robot/a/config",
            "homeassistant/switch/a/state",
            "home/switch/a/config",
            "homeassistants/switch/a/config",
            "homeassistant/status",
        ] {
            assert_eq!(place(topic), None, "{topic}");
        }
        let odd = ["a.b", "a/b/c", "ü", "a b", "/a", ""];
        for name in odd {
            let topic = format!("homeassistant/switch/{name}/config");
            let read = place(&topic).map(|place| read(place, "{}"));
            assert_eq!(read, Some(Err(Problem::NotReadable)), "{name}");
        }
    }

    #[test]
    fn an_announcement_has_a_size() -> Result<(), &'static str> {
        let of_size = |size: usize| format!("{{\"a\": \"{}\"}}", "x".repeat(size - 9));
        let switch = place("homeassistant/switch/a/config").ok_or("no place")?;
        assert!(read(switch, &of_size(MAX_ANNOUNCEMENT)).is_ok());
        assert_eq!(
            read(switch, &of_size(MAX_ANNOUNCEMENT + 1)),
            Err(Problem::TooLong)
        );
        let device = place("homeassistant/device/a/config").ok_or("no place")?;
        let long = of_size(MAX_DEVICE_ANNOUNCEMENT + 1);
        assert_eq!(read(device, &long), Err(Problem::TooLong));
        // One for a device holds more than one for a thing.
        let most = of_size(MAX_DEVICE_ANNOUNCEMENT);
        assert_ne!(read(device, &most), Err(Problem::TooLong));
        assert_eq!(MAX_DEVICE_ANNOUNCEMENT, 262_144);
        let base = json!({ "~": "x".repeat(MAX_BASE + 1) }).to_string();
        assert_eq!(read(switch, &base), Err(Problem::Value("~")));
        Ok(())
    }

    #[test]
    fn a_device_can_say_that_it_moves() -> Result<(), &'static str> {
        let switch = place("homeassistant/switch/a/config").ok_or("no place")?;
        for moves in [
            r#"{"migrate_discovery": true}"#,
            r#"{"migr_discvry": true}"#,
        ] {
            assert_eq!(read(switch, moves), Ok(Announcement::Moves));
        }
        let problem = Err(Problem::Value("migrate_discovery"));
        assert_eq!(read(switch, r#"{"migr_discvry": 5}"#), problem);
        assert_eq!(read(switch, r#"{"migr_discvry": true, "a": 1}"#), problem);
        Ok(())
    }
}
