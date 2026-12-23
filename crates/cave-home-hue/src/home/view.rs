// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/v2/{entity,device,group,sensor,binary_sensor,hue_event}.py
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/{event,const}.py
//! What a bridge knows, as things of the home: which lamps, sensors and
//! buttons there are, how they are called, where they are and how they are.

use super::light::Look;
use super::link::Target;
use super::words::{Language, Part};
use crate::v2::events::{EventType, HueEvent};
use crate::v2::state::Resources;
use cave_home_core::util::slugify;
use cave_home_hub::{Attributes, DeviceInfo};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The device family of this adapter, and the scope of its identifiers.
pub const PLATFORM: &str = "hue";

/// Everything a bridge brings into the home.
pub struct View {
    /// The names of the Hue rooms, by their ids.
    pub rooms: BTreeMap<String, String>,
    /// Lamps come before the groups they are in.
    pub things: Vec<Thing>,
}

/// One entity of the home.
pub struct Thing {
    pub domain: &'static str,
    /// The id of the resource, which the bridge never gives to another one.
    pub id: String,
    /// The id of the device, the room or the zone it belongs to.
    pub owner: String,
    pub name: String,
    pub device: DeviceInfo,
    /// The id of the Hue room it is in.
    pub room: Option<String>,
    /// Where commands for it go.
    pub target: Option<Target>,
    /// How it is, for a lamp or several together.
    pub look: Option<Look>,
    pub is_available: bool,
    /// `None` for a button: its state is when it was pressed last, and the
    /// bridge does not know that.
    pub state: Option<String>,
    pub attributes: Attributes,
    /// The ids of the lamps in it, for a group.
    pub lamps: Option<Vec<String>>,
}

/// A button that was pressed, or a dial that was turned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Press {
    pub id: String,
    /// For the event `hue_event`, without the id of the device.
    pub data: Value,
    /// For the entity: the type of the event, and what else there is to say.
    pub event_type: String,
    pub details: Attributes,
}

/// What `name` says in `resource`, or nothing.
fn text<'a>(resource: &'a Value, name: &str) -> &'a str {
    resource[name].as_str().unwrap_or_default()
}

/// The ids in the list `name` of `resource`.
fn ids<'a>(resource: &'a Value, name: &str) -> impl Iterator<Item = &'a str> {
    let list = resource[name].as_array().into_iter().flatten();
    list.filter_map(|reference| reference["rid"].as_str())
}

/// The name of a device, a room, a zone or a scene.
fn name(resource: &Value) -> &str {
    text(&resource["metadata"], "name")
}

fn attributes(value: &Value) -> Attributes {
    let fields = value.as_object().into_iter().flatten();
    fields
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// Where things are and what they belong to, looked up once.
struct Index<'a> {
    known: &'a Resources,
    language: Language,
    /// The device of a service, by the id of the service.
    device_of: HashMap<&'a str, &'a str>,
    /// The room of a device, by the id of the device.
    room_of: HashMap<&'a str, (&'a str, &'a str)>,
    /// The lamps that say how they are, by their ids.
    lamps: BTreeMap<&'a str, Look>,
}

impl View {
    pub fn of(known: &Resources, language: Language) -> Self {
        let index = Index::new(known, language);
        let mut things: Vec<Thing> = known
            .of_type("light")
            .filter_map(|(id, lamp)| index.lamp(id, lamp))
            .collect();
        things.extend(
            known
                .of_type("grouped_light")
                .filter_map(|(id, group)| index.group(id, group)),
        );
        for kind in SENSORS {
            let sensors = known.of_type(kind);
            things.extend(sensors.filter_map(|(id, sensor)| index.sensor(kind, id, sensor)));
        }
        let rooms = known.of_type("room");
        Self {
            rooms: rooms
                .map(|(id, room)| (id.to_owned(), name(room).to_owned()))
                .collect(),
            things,
        }
    }
}

/// What a device can measure or tell, by the types of the bridge.
const SENSORS: [&str; 7] = [
    "motion",
    "contact",
    "temperature",
    "light_level",
    "device_power",
    "button",
    "relative_rotary",
];

/// What the buttons of most switches tell (`DEFAULT_BUTTON_EVENT_TYPES`).
const PRESSES: [&str; 5] = [
    "initial_press",
    "repeat",
    "short_release",
    "long_press",
    "long_release",
];

/// A switch without a battery, which tells only the first of them
/// (`DEVICE_SPECIFIC_EVENT_TYPES`).
const TAP_SWITCH: &str = "Hue tap switch";

impl<'a> Index<'a> {
    fn new(known: &'a Resources, language: Language) -> Self {
        let mut device_of = HashMap::new();
        for (id, device) in known.of_type("device") {
            device_of.extend(ids(device, "services").map(|service| (service, id)));
        }
        let mut room_of = HashMap::new();
        for (id, room) in known.of_type("room") {
            room_of.extend(ids(room, "children").map(|device| (device, (id, name(room)))));
        }
        let lamps = known.of_type("light");
        Self {
            known,
            language,
            device_of,
            room_of,
            lamps: lamps
                .filter_map(|(id, lamp)| Some((id, Look::of(lamp)?)))
                .collect(),
        }
    }

    /// The device of the service `id`, which says itself whose it is.
    fn device(&self, id: &str, service: &'a Value) -> Option<(&'a str, &'a Value)> {
        let owner = service["owner"]["rid"].as_str();
        let device_id = owner.or_else(|| self.device_of.get(id).copied())?;
        let device = self.known.get(device_id)?;
        (text(device, "type") == "device").then_some((device_id, device))
    }

    fn radio(&self, device: &Value) -> Option<&'a Value> {
        ids(device, "services")
            .filter_map(|service| self.known.get(service))
            .find(|service| text(service, "type") == "zigbee_connectivity")
    }

    /// A thing that belongs to a device: `domain`, its name and how it is are
    /// for the caller to say.
    fn part(&self, id: &str, service: &'a Value) -> Option<Thing> {
        let (device_id, device) = self.device(id, service)?;
        let radio = self.radio(device);
        let room = self.room_of.get(device_id);
        let product = &device["product_data"];
        let said = |name: &str| product[name].as_str().map(str::to_owned);
        let address = radio.and_then(|radio| radio["mac_address"].as_str());
        Some(Thing {
            domain: "sensor",
            id: id.to_owned(),
            owner: device_id.to_owned(),
            name: name(device).to_owned(),
            device: DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), device_id.to_owned())],
                connections: address
                    .map(|address| ("mac".to_owned(), address.to_lowercase()))
                    .into_iter()
                    .collect(),
                manufacturer: said("manufacturer_name"),
                model: said("product_name"),
                name: Some(name(device).to_owned()),
                sw_version: said("software_version"),
                suggested_area: room.map(|(_, name)| (*name).to_owned()),
                ..DeviceInfo::default()
            },
            room: room.map(|(id, _)| (*id).to_owned()),
            target: None,
            look: None,
            is_available: radio.is_none_or(|radio| radio["status"] == json!("connected")),
            state: None,
            attributes: Attributes::new(),
            lamps: None,
        })
    }

    fn lamp(&self, id: &str, lamp: &'a Value) -> Option<Thing> {
        let look = self.lamps.get(id)?;
        let mut attributes = look.attributes();
        attributes.insert("mode".to_owned(), lamp["mode"].clone());
        let dynamics = lamp["dynamics"]["status"].clone();
        attributes.insert("dynamics".to_owned(), dynamics);
        let part = self.part(id, lamp)?;
        Some(Thing {
            domain: "light",
            target: Some(Target {
                is_group: false,
                id: id.to_owned(),
                can: look.can.clone(),
                devices: vec![part.owner.clone()],
            }),
            look: Some(look.clone()),
            state: Some(on_off(look.is_on)),
            attributes,
            ..part
        })
    }

    /// The lamps of a room or a zone together.
    fn group(&self, id: &str, group: &Value) -> Option<Thing> {
        let whole_id = group["owner"]["rid"].as_str()?;
        let whole = self.known.get(whole_id)?;
        let (kind, model) = match text(whole, "type") {
            "room" => ("room", "Room"),
            "zone" => ("zone", "Zone"),
            // All lamps of the house, and groups that no person has made.
            _ => return None,
        };
        let children: BTreeSet<&str> = ids(whole, "children").collect();
        let inside: Vec<(&str, &Look)> = self
            .lamps
            .iter()
            .filter(|(id, _)| {
                let device = self.known.get(id).and_then(|lamp| self.device(id, lamp));
                children.contains(*id) || device.is_some_and(|(id, _)| children.contains(id))
            })
            .map(|(id, look)| (*id, look))
            .collect();
        let looks: Vec<Look> = inside.iter().map(|(_, look)| (*look).clone()).collect();
        let look = Look::together(group["on"]["on"].as_bool()?, &looks);
        let devices: BTreeMap<&str, &Value> = inside
            .iter()
            .filter_map(|(id, _)| self.device(id, self.known.get(id)?))
            .collect();
        let names: BTreeSet<&str> = devices.values().map(|device| name(device)).collect();
        let scenes: BTreeSet<&str> = self
            .known
            .of_type("scene")
            .filter(|(_, scene)| text(&scene["group"], "rid") == whole_id)
            .map(|(_, scene)| name(scene))
            .collect();
        let mut shown = look.attributes();
        shown.extend(attributes(&json!({
            "is_hue_group": true,
            "hue_scenes": scenes,
            "hue_type": kind,
            "lights": names,
            "dynamics": look.is_dynamic,
        })));
        let is_room = kind == "room";
        Some(Thing {
            domain: "light",
            id: id.to_owned(),
            owner: whole_id.to_owned(),
            name: name(whole).to_owned(),
            device: DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), whole_id.to_owned())],
                model: Some(model.to_owned()),
                name: Some(name(whole).to_owned()),
                suggested_area: is_room.then(|| name(whole).to_owned()),
                ..DeviceInfo::default()
            },
            room: is_room.then(|| whole_id.to_owned()),
            target: Some(Target {
                is_group: true,
                id: id.to_owned(),
                can: look.can.clone(),
                devices: devices.keys().map(|id| (*id).to_owned()).collect(),
            }),
            is_available: true,
            state: Some(on_off(look.is_on)),
            look: Some(look),
            attributes: shown,
            lamps: Some(inside.iter().map(|(id, _)| (*id).to_owned()).collect()),
        })
    }

    fn sensor(&self, kind: &str, id: &str, sensor: &'a Value) -> Option<Thing> {
        let mut thing = self.part(id, sensor)?;
        // Switched off in the Hue app, it says nothing that counts.
        let is_enabled = sensor["enabled"] != json!(false);
        let measured = |unit: &str, class: &str| json!({"device_class": class, "unit_of_measurement": unit, "state_class": "measurement"});
        let (part, state, shown) = match kind {
            "motion" => {
                let motion = &sensor["motion"];
                let report = motion["motion_report"]["motion"].as_bool();
                let is_there = report.or_else(|| motion["motion"].as_bool());
                let state = is_there.filter(|_| is_enabled).map(on_off);
                thing.domain = "binary_sensor";
                (Part::Motion, state, json!({"device_class": "motion"}))
            }
            "contact" => {
                let report = sensor["contact_report"]["state"].as_str();
                let state = report.filter(|_| is_enabled);
                thing.domain = "binary_sensor";
                (
                    Part::Opening,
                    state.map(|state| on_off(state != "contact")),
                    json!({"device_class": "opening"}),
                )
            }
            "temperature" => {
                let said = &sensor["temperature"];
                let report = said["temperature_report"]["temperature"].as_f64();
                let degrees = report.or_else(|| said["temperature"].as_f64());
                let state = degrees.map(|degrees| format!("{degrees:.1}"));
                (Part::Temperature, state, measured("°C", "temperature"))
            }
            "light_level" => {
                let said = &sensor["light"];
                let report = said["light_level_report"]["light_level"].as_f64();
                let level = report.or_else(|| said["light_level"].as_f64());
                // The bridge tells the logarithm of it, as the eye does.
                let lux = level.map(|level| 10_f64.powf((level - 1.0) / 10_000.0).trunc());
                let mut shown = measured("lx", "illuminance");
                let level = level.map(super::light::whole);
                shown["light_level"] = json!(level);
                (Part::LightLevel, lux.map(|lux| format!("{lux:.0}")), shown)
            }
            "device_power" => {
                let power = &sensor["power_state"];
                let mut shown = measured("%", "battery");
                if let Some(state) = power["battery_state"].as_str() {
                    shown["battery_state"] = json!(state);
                }
                let level = power["battery_level"].as_u64();
                (Part::Battery, level.map(|level| level.to_string()), shown)
            }
            "button" => {
                let number = sensor["metadata"]["control_id"].as_u64()?;
                let types: &[&str] = if thing.device.model.as_deref() == Some(TAP_SWITCH) {
                    &PRESSES[..1]
                } else {
                    &PRESSES
                };
                let shown = json!({"device_class": "button", "event_types": types});
                thing.domain = "event";
                (Part::Button(number), None, shown)
            }
            "relative_rotary" => {
                let types = ["clock_wise", "counter_clock_wise"];
                let shown = json!({"device_class": "button", "event_types": types});
                thing.domain = "event";
                (Part::Dial, None, shown)
            }
            _ => return None,
        };
        thing.name = part.name(&thing.name, self.language);
        if thing.domain != "event" {
            thing.state = Some(state.unwrap_or_else(|| "unknown".to_owned()));
        }
        thing.attributes = attributes(&shown);
        Some(thing)
    }
}

fn on_off(is_on: bool) -> String {
    if is_on { "on" } else { "off" }.to_owned()
}

/// The buttons that `event` says were pressed. `known` has the event in it
/// already.
///
/// Only an event with a new report is a press. The last report of a button is
/// also there when somebody looks at everything.
pub fn presses(known: &Resources, event: &HueEvent) -> Vec<Press> {
    if event.kind != EventType::ResourceUpdated {
        return Vec::new();
    }
    let changes = event.data.iter();
    changes.filter_map(|change| press(known, change)).collect()
}

fn press(known: &Resources, change: &Value) -> Option<Press> {
    let id = change["id"].as_str()?;
    let button = known.get(id)?;
    let device = known.get(button["owner"]["rid"].as_str()?)?;
    if let Some(event_type) = change["button"]["button_report"]["event"].as_str() {
        return Some(Press {
            id: id.to_owned(),
            data: json!({
                "id": slugify(&format!("{} Button", name(device))),
                "unique_id": id,
                "type": event_type,
                "subtype": button["metadata"]["control_id"],
            }),
            event_type: event_type.to_owned(),
            details: Attributes::new(),
        });
    }
    let report = &change["relative_rotary"]["rotary_report"];
    let rotation = &report["rotation"];
    let (action, direction) = (report["action"].as_str()?, rotation["direction"].as_str()?);
    let (duration, steps) = (&rotation["duration"], &rotation["steps"]);
    Some(Press {
        id: id.to_owned(),
        data: json!({
            "unique_id": id, "type": action, "subtype": direction,
            "duration": duration, "steps": steps,
        }),
        event_type: direction.to_owned(),
        details: attributes(&json!({"duration": duration, "steps": steps, "action": action})),
    })
}
