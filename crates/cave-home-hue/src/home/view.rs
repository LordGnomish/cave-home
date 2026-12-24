// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
// Copyright 2026 cave-home contributors
// Source: home-assistant/core homeassistant/components/hue/v2/{entity,device,group,sensor,binary_sensor,hue_event}.py
// Source: home-assistant/core homeassistant/components/hue/switch.py
// Source: home-assistant/core homeassistant/components/hue/{event,const}.py
//! What a bridge knows, as things of the home: which lamps, sensors and
//! buttons there are, how they are called, where they are and how they are.

use super::light::{Look, whole as whole_number};
use super::link::Target;
use super::words::{Language, Part, automation_name};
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
    /// What it turns on and off, for a switch.
    pub switched: Option<Switched>,
    /// What there is to choose from, each with the id of its scene.
    pub choices: Vec<(String, String)>,
    /// Whether it is a scene that changes with the time of the day by itself.
    pub is_smart: bool,
    /// How it is, for a lamp or several together.
    pub look: Option<Look>,
    pub is_available: bool,
    /// `None` for a button: its state is when it was pressed last, and the
    /// bridge does not know that. For a scene it is when it was chosen last, in
    /// the words of the bridge, if that says so.
    pub state: Option<String>,
    pub attributes: Attributes,
    /// The ids of the lamps in it, for a group.
    pub lamps: Option<Vec<String>>,
}

/// Something of the bridge that can be on or off without being a lamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switched {
    /// The type of its resource.
    pub kind: &'static str,
    /// Whether it runs or stands, as a film does, and is not only allowed to.
    pub runs: bool,
}

impl Switched {
    const fn enabled(kind: &'static str) -> Self {
        Self { kind, runs: false }
    }

    /// What the bridge is asked for so that it is on or off.
    pub fn body(self, is_on: bool) -> Value {
        if self.runs {
            let what = if is_on { "start" } else { "stop" };
            json!({"trigger": {what: {}}})
        } else {
            json!({ "enabled": is_on })
        }
    }
}

impl Thing {
    pub fn is_scene(&self) -> bool {
        self.domain == "scene"
    }
}

/// A button that was pressed, or a dial that was turned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Press {
    pub id: String,
    /// For the event `hue_event`, without the id of the device. There is none
    /// for a bell, as in Home Assistant.
    pub data: Option<Value>,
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
    /// The room or the zone of lamps together, by the id of these. A bridge can
    /// say of the lamps of a room that they are those of a zone, and only what the
    /// room and the zone say themselves is right (`get_zone` of aiohue 4.9.4).
    whole_of: HashMap<&'a str, &'a str>,
    /// The lamps that say how they are, by their ids.
    lamps: BTreeMap<&'a str, Look>,
    /// The addresses in the radio network that several devices have: a module
    /// with two outputs is two devices with one.
    shared_addresses: BTreeSet<&'a str>,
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
        for (kind, part) in ENABLED {
            let sensors = known.of_type(kind);
            things
                .extend(sensors.filter_map(|(id, sensor)| index.enabling(kind, part, id, sensor)));
        }
        for kind in ["scene", "smart_scene"] {
            let scenes = known.of_type(kind);
            things.extend(scenes.filter_map(|(id, scene)| index.scene(id, scene)));
        }
        for (id, area) in known.of_type("motion_area_configuration") {
            things.extend(index.area_switch(id, area));
        }
        for (id, automation) in known.of_type("behavior_instance") {
            things.extend(index.automation(id, automation));
        }
        for kind in ["room", "zone"] {
            let wholes = known.of_type(kind);
            things.extend(wholes.filter_map(|(id, _)| index.choice(id)));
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
const SENSORS: [&str; 14] = [
    "motion",
    "camera_motion",
    "grouped_motion",
    "security_area_motion",
    "entertainment_configuration",
    "tamper",
    "grouped_light_level",
    "bell_button",
    "contact",
    "temperature",
    "light_level",
    "device_power",
    "button",
    "relative_rotary",
];

/// The sensors that a person can switch off, and what the switch is called.
const ENABLED: [(&str, Part); 2] = [
    ("motion", Part::MotionEnabled),
    ("light_level", Part::LightEnabled),
];

/// What the buttons of most switches tell (`DEFAULT_BUTTON_EVENT_TYPES`).
const PRESSES: [&str; 5] = [
    "initial_press",
    "repeat",
    "short_release",
    "long_press",
    "long_release",
];

/// What a dial tells.
const TURNS: [&str; 2] = ["clock_wise", "counter_clock_wise"];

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
        let mut whole_of = HashMap::new();
        for (id, whole) in known.of_type("room").chain(known.of_type("zone")) {
            whole_of.extend(ids(whole, "services").map(|service| (service, id)));
        }
        let lamps = known.of_type("light");
        let mut addresses = BTreeSet::new();
        let radios = known.of_type("zigbee_connectivity");
        let shared_addresses = radios
            .filter_map(|(_, radio)| radio["mac_address"].as_str())
            .filter(|address| !addresses.insert(*address))
            .collect();
        Self {
            known,
            whole_of,
            language,
            device_of,
            room_of,
            lamps: lamps
                .filter_map(|(id, lamp)| Some((id, Look::of(lamp)?)))
                .collect(),
            shared_addresses,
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
        // The home takes two devices with one address for one.
        let address = radio
            .and_then(|radio| radio["mac_address"].as_str())
            .filter(|address| !self.shared_addresses.contains(address));
        Some(Thing {
            domain: "sensor",
            id: id.to_owned(),
            owner: device_id.to_owned(),
            name: name(device).to_owned(),
            device: DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), device_id.to_owned())],
                connections: address
                    .map(|address| ("zigbee".to_owned(), address.to_lowercase()))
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
            switched: None,
            choices: Vec::new(),
            is_smart: false,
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

    /// Something of the room, the zone or the group of devices `whole_id` as a
    /// whole. It is of no device, so it is always there; the rest is for the
    /// caller to say.
    fn of_whole(&self, id: &str, whole_id: &str) -> Option<Thing> {
        let whole = self.known.get(whole_id)?;
        let kind = text(whole, "type");
        let model = match kind {
            "room" => "Room",
            "zone" => "Zone",
            "service_group" => "Service Group",
            // All lamps of the house, and groups that no person has made.
            _ => return None,
        };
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
            target: None,
            switched: None,
            choices: Vec::new(),
            is_smart: false,
            look: None,
            is_available: true,
            state: None,
            attributes: Attributes::new(),
            lamps: None,
        })
    }

    /// The lamps of a room or a zone together.
    fn group(&self, id: &str, group: &Value) -> Option<Thing> {
        let owner = || group["owner"]["rid"].as_str();
        let whole_id = self.whole_of.get(id).copied().or_else(owner)?;
        let whole = self.known.get(whole_id)?;
        let kind = text(whole, "type");
        let part = self
            .of_whole(id, whole_id)
            .filter(|_| ["room", "zone"].contains(&kind))?;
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
            .chain(self.known.of_type("smart_scene"))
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
        Some(Thing {
            target: Some(Target {
                is_group: true,
                id: id.to_owned(),
                can: look.can.clone(),
                devices: devices.keys().map(|id| (*id).to_owned()).collect(),
            }),
            state: Some(on_off(look.is_on)),
            look: Some(look),
            attributes: shown,
            lamps: Some(inside.iter().map(|(id, _)| (*id).to_owned()).collect()),
            ..part
        })
    }

    /// A scene, which belongs to a room or a zone.
    fn scene(&self, id: &str, scene: &'a Value) -> Option<Thing> {
        let whole_id = scene["group"]["rid"].as_str()?;
        let whole = self.known.get(whole_id)?;
        let kind = text(whole, "type");
        let part = self
            .of_whole(id, whole_id)
            .filter(|_| ["room", "zone"].contains(&kind))?;
        let own_name = name(scene);
        let mut shown = json!({
            "group_name": name(whole), "group_type": kind, "name": own_name,
        });
        let is_smart = text(scene, "type") == "smart_scene";
        if is_smart {
            let is_active = scene["state"] == json!("active");
            shown["is_active"] = json!(is_active);
            let slot = &scene["active_timeslot"];
            if is_active && slot.is_object() {
                shown["active_timeslot_id"] = slot["timeslot_id"].clone();
                shown["active_timeslot_name"] = slot["weekday"].clone();
                if let Some(scene) = self.scene_of_now(scene) {
                    shown["active_scene"] = json!(name(scene));
                }
            }
        } else {
            let palette = &scene["palette"];
            let has_several =
                |name: &str| palette[name].as_array().is_some_and(|list| list.len() > 1);
            let of_lamps = scene["actions"].as_array().into_iter().flatten();
            let of_lamps = of_lamps.map(|action| &action["action"]["dimming"]["brightness"]);
            let percent = palette["dimming"][0]["brightness"].as_f64().or_else(|| {
                let mut of_lamps = of_lamps;
                of_lamps.find_map(Value::as_f64)
            });
            let brightness = percent.map(|percent| whole_number(percent / 100.0 * 255.0));
            shown["speed"] = scene["speed"].clone();
            shown["brightness"] = json!(brightness);
            shown["is_dynamic"] = json!(has_several("color") || has_several("color_temperature"));
        }
        // When it was chosen last.
        let chosen = scene["status"]["last_recall"].as_str();
        Some(Thing {
            domain: "scene",
            name: format!("{} {own_name}", part.name),
            is_smart,
            state: chosen.map(str::to_owned),
            attributes: attributes(&shown),
            ..part
        })
    }

    /// The scene that `smart` shows at this time of the day.
    ///
    /// Home Assistant counts the times of all days in one row, and ends with
    /// one of the next day if there is one. Here it is a time of the day that
    /// the bridge names.
    fn scene_of_now(&self, smart: &Value) -> Option<&'a Value> {
        let slot = &smart["active_timeslot"];
        let number = usize::try_from(slot["timeslot_id"].as_u64()?).ok()?;
        let days = smart["week_timeslots"].as_array()?;
        let today = days.iter().find(|day| {
            let days = day["recurrence"].as_array();
            days.is_some_and(|days| days.contains(&slot["weekday"]))
        })?;
        let scene = today["timeslots"][number]["target"]["rid"].as_str()?;
        self.known.get(scene)
    }

    /// What `sensor` belongs to: a device, several things together, or the
    /// bridge itself. `None` if it is of no use to the household.
    fn sensed(&self, kind: &str, id: &str, sensor: &'a Value) -> Option<Thing> {
        let owner = &sensor["owner"]["rid"];
        match kind {
            "grouped_motion" | "grouped_light_level" => {
                let owner = owner.as_str()?;
                // The bridge makes one for every room, also if there is only
                // one thing in it.
                let count = ids(self.known.get(owner)?, "children").count();
                self.of_whole(id, owner).filter(|_| count > 1)
            }
            "security_area_motion" => {
                let mut areas = self.known.of_type("motion_area_configuration");
                let (_, area) =
                    areas.find(|(_, area)| ids(area, "services").any(|service| service == id))?;
                Some(Thing {
                    name: text(area, "name").to_owned(),
                    ..self.of_area(id, area)?
                })
            }
            "entertainment_configuration" => self.of_bridge(id),
            _ => self.part(id, sensor),
        }
    }

    /// Something of the bridge itself, which is always there. The rest is for
    /// the caller to say.
    fn of_bridge(&self, id: &str) -> Option<Thing> {
        let (_, bridge) = self.known.of_type("bridge").next()?;
        let bridge_id = text(bridge, "id");
        let device = self.device(bridge_id, bridge);
        let (owner, called) =
            device.map_or((bridge_id, "Hue Bridge"), |(id, device)| (id, name(device)));
        Some(Thing {
            domain: "binary_sensor",
            id: id.to_owned(),
            owner: owner.to_owned(),
            name: called.to_owned(),
            device: DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), owner.to_owned())],
                name: Some(called.to_owned()),
                ..DeviceInfo::default()
            },
            room: None,
            target: None,
            switched: None,
            choices: Vec::new(),
            is_smart: false,
            look: None,
            is_available: true,
            state: None,
            attributes: Attributes::new(),
            lamps: None,
        })
    }

    /// Something of the place in which lamps notice who moves: of its room or
    /// zone, or of the bridge if it is the whole home.
    fn of_area(&self, id: &str, area: &Value) -> Option<Thing> {
        let whole_id = area["group"]["rid"].as_str()?;
        let whole = self.known.get(whole_id);
        if whole.is_some_and(|whole| ["room", "zone"].contains(&text(whole, "type"))) {
            self.of_whole(id, whole_id)
        } else {
            self.of_bridge(id)
        }
    }

    /// Whether somebody moves in `area`, whose service `safe` says so.
    ///
    /// One of its two services does, and the other one keeps what it said some
    /// time ago. The one for lamps goes first: it is the one if lamps follow
    /// the area.
    fn moves(&self, area: &Value, safe: &Value) -> Option<bool> {
        let is_running = area["enabled"] == json!(true) && area["health"] != json!("not_running");
        let services = ids(area, "services").filter_map(|service| self.known.get(service));
        let mut for_lamps =
            services.filter(|service| text(service, "type") == "convenience_area_motion");
        let sources = for_lamps.next().into_iter().chain([safe]);
        let mut said = sources
            .filter(|source| source["enabled"] == json!(true))
            .filter(|source| source["motion"]["motion_valid"] != json!(false))
            .filter_map(|source| moving(&source["motion"]));
        said.next().filter(|_| is_running)
    }

    /// The switch for the motion area `area`.
    fn area_switch(&self, id: &str, area: &Value) -> Option<Thing> {
        let is_enabled = area["enabled"].as_bool()?;
        let of_area = self.of_area(id, area)?;
        Some(Thing {
            name: Part::MotionAware.name(&of_area.name, self.language),
            ..switch(
                of_area,
                Switched::enabled("motion_area_configuration"),
                is_enabled,
            )
        })
    }

    /// The switch for an automation that somebody has made in the Hue app. What
    /// else the bridge has of the kind is how a device is set up, and goes on
    /// when it is switched off.
    fn automation(&self, id: &str, automation: &Value) -> Option<Thing> {
        let script = self.known.get(automation["script_id"].as_str()?)?;
        if script["metadata"]["category"] != json!("automation") {
            return None;
        }
        let run_state = automation["state"]["pm_state"].as_str();
        let is_on = run_state.map_or_else(
            || automation["enabled"].as_bool(),
            |state| Some(state == "started"),
        );
        let switched = Switched {
            kind: "behavior_instance",
            runs: run_state.is_some(),
        };
        Some(Thing {
            name: automation_name(name(automation), self.language),
            ..switch(self.of_bridge(id)?, switched, is_on?)
        })
    }

    /// The scenes of the room or the zone `whole_id` to choose from. `None` if
    /// there is none.
    fn choice(&self, whole_id: &str) -> Option<Thing> {
        let scenes = ["scene", "smart_scene"].map(|kind| self.known.of_type(kind));
        let scenes = scenes.into_iter().flatten();
        let mut scenes: Vec<(&str, &str, &Value)> = scenes
            .filter(|(_, scene)| text(&scene["group"], "rid") == whole_id)
            .map(|(id, scene)| (name(scene), id, scene))
            .collect();
        scenes.sort_by_key(|(name, id, _)| (*name, *id));
        let mut choices: Vec<(String, String)> = Vec::new();
        for (name, id, _) in &scenes {
            // The app allows a name to be there twice.
            let numbered = (2..).map(|number| format!("{name} ({number})"));
            let mut names = std::iter::once((*name).to_owned()).chain(numbered);
            let is_free = |option: &String| choices.iter().all(|(there, _)| there != option);
            let option = names.find(is_free)?;
            choices.push((option, (*id).to_owned()));
        }
        // One that goes with the day stays chosen while it shows another one.
        let shown = |(_, _, scene): &&(&str, &str, &Value)| {
            let active = &scene["status"]["active"];
            active.is_string() && *active != json!("inactive")
        };
        let goes_with_the_day = scenes
            .iter()
            .find(|(_, _, scene)| scene["state"] == json!("active"));
        let last = scenes
            .iter()
            .filter(shown)
            .max_by_key(|(_, _, scene)| text(&scene["status"], "last_recall"));
        let chosen = goes_with_the_day.or(last).map(|(_, id, _)| *id);
        let (option, _) = choices
            .iter()
            .find(|(_, id)| Some(id.as_str()) == chosen)
            .cloned()
            .unzip();
        let options: Vec<&String> = choices.iter().map(|(option, _)| option).collect();
        let shown = attributes(&json!({ "options": options }));
        let id = format!("{whole_id}_scene_select");
        let whole = self.of_whole(&id, whole_id)?;
        (!choices.is_empty()).then(|| Thing {
            domain: "select",
            name: Part::Scene.name(&whole.name, self.language),
            state: Some(option.unwrap_or_else(|| "unknown".to_owned())),
            attributes: shown,
            choices,
            ..whole
        })
    }

    fn sensor(&self, kind: &str, id: &str, sensor: &'a Value) -> Option<Thing> {
        let mut thing = self.sensed(kind, id, sensor)?;
        let told = if let Some(mut told) = noticed(kind, sensor) {
            thing.domain = "binary_sensor";
            if kind == "security_area_motion" {
                let mut areas = self.known.of_type("motion_area_configuration");
                let area = areas.find(|(_, area)| ids(area, "services").any(|one| one == id));
                told.state = area
                    .and_then(|(_, area)| self.moves(area, sensor))
                    .map(on_off);
            }
            told
        } else if let Some(told) = measured(kind, sensor) {
            thing.domain = "sensor";
            told
        } else {
            thing.domain = "event";
            let is_tap = thing.device.model.as_deref() == Some(TAP_SWITCH);
            pressed(kind, sensor, is_tap)?
        };
        if let Some(part) = told.part {
            thing.name = part.name(&thing.name, self.language);
        }
        if kind == "entertainment_configuration" {
            thing.name = format!("{} {}", thing.name, name(sensor));
        }
        if thing.domain != "event" {
            thing.state = Some(told.state.unwrap_or_else(|| "unknown".to_owned()));
        }
        thing.attributes = attributes(&told.shown);
        Some(thing)
    }

    /// The switch `part` of `sensor`, which turns that on and off.
    fn enabling(
        &self,
        kind: &'static str,
        part: Part,
        id: &str,
        sensor: &'a Value,
    ) -> Option<Thing> {
        let is_enabled = sensor["enabled"].as_bool()?;
        let of_device = self.part(id, sensor)?;
        Some(Thing {
            name: part.name(&of_device.name, self.language),
            ..switch(of_device, Switched::enabled(kind), is_enabled)
        })
    }
}

/// Whether somebody moves, by what a sensor says of it.
fn moving(motion: &Value) -> Option<bool> {
    let report = motion["motion_report"]["motion"].as_bool();
    report.or_else(|| motion["motion"].as_bool())
}

/// `thing` as the switch for `switched`.
fn switch(thing: Thing, switched: Switched, is_on: bool) -> Thing {
    Thing {
        domain: "switch",
        switched: Some(switched),
        state: Some(on_off(is_on)),
        attributes: attributes(&json!({"device_class": "switch"})),
        ..thing
    }
}

/// What a sensor tells.
struct Told {
    /// What it is called behind the name of its device, `None` if it has a
    /// name of its own.
    part: Option<Part>,
    /// `None` if nobody knows, and for a button.
    state: Option<String>,
    /// The attributes.
    shown: Value,
}

/// A sensor that notices something or does not, `None` for any other.
fn noticed(kind: &str, sensor: &Value) -> Option<Told> {
    // Switched off in the Hue app, it says nothing that counts.
    let is_enabled = sensor["enabled"] != json!(false);
    let (part, is_so, class) = match kind {
        "motion" | "camera_motion" | "grouped_motion" | "security_area_motion" => {
            let part = (kind != "security_area_motion").then_some(Part::Motion);
            (part, moving(&sensor["motion"]), "motion")
        }
        "contact" => {
            let report = sensor["contact_report"]["state"].as_str();
            let is_open = report.map(|state| state != "contact");
            (Some(Part::Opening), is_open, "opening")
        }
        "tamper" => {
            let last = &sensor["tamper_reports"][0]["state"];
            (
                Some(Part::Tamper),
                Some(*last == json!("tampered")),
                "tamper",
            )
        }
        "entertainment_configuration" => {
            let is_active = sensor["status"] == json!("active");
            (Some(Part::Entertainment), Some(is_active), "running")
        }
        _ => return None,
    };
    Some(Told {
        part,
        state: is_so.filter(|_| is_enabled).map(on_off),
        shown: json!({ "device_class": class }),
    })
}

/// A sensor that measures something, `None` for any other.
fn measured(kind: &str, sensor: &Value) -> Option<Told> {
    let (part, state, unit, class, more) = match kind {
        "temperature" => {
            let said = &sensor["temperature"];
            let report = said["temperature_report"]["temperature"].as_f64();
            let degrees = report.or_else(|| said["temperature"].as_f64());
            let state = degrees.map(|degrees| format!("{degrees:.1}"));
            (Part::Temperature, state, "°C", "temperature", None)
        }
        "light_level" | "grouped_light_level" => {
            let said = &sensor["light"];
            let report = said["light_level_report"]["light_level"].as_f64();
            let level = report.or_else(|| said["light_level"].as_f64());
            // The bridge tells the logarithm of it, as the eye does.
            let lux = level.map(|level| 10_f64.powf((level - 1.0) / 10_000.0).trunc());
            let state = lux.map(|lux| format!("{lux:.0}"));
            let more = ("light_level", json!(level.map(whole_number)));
            (Part::LightLevel, state, "lx", "illuminance", Some(more))
        }
        "device_power" => {
            let power = &sensor["power_state"];
            let state = power["battery_level"].as_u64();
            let more = power["battery_state"].as_str();
            let more = more.map(|state| ("battery_state", json!(state)));
            let state = state.map(|level| level.to_string());
            (Part::Battery, state, "%", "battery", more)
        }
        _ => return None,
    };
    let mut shown = json!({
        "device_class": class, "unit_of_measurement": unit, "state_class": "measurement",
    });
    if let Some((name, value)) = more {
        shown[name] = value;
    }
    Some(Told {
        part: Some(part),
        state,
        shown,
    })
}

/// A button or a dial, `None` for anything else. `is_tap`: it is a switch
/// without a battery.
fn pressed(kind: &str, button: &Value, is_tap: bool) -> Option<Told> {
    let (part, types, class) = match kind {
        "button" => {
            let number = button["metadata"]["control_id"].as_u64()?;
            let types = if is_tap { &PRESSES[..1] } else { &PRESSES };
            (Part::Button(number), types, "button")
        }
        "bell_button" => (Part::Doorbell, &PRESSES[..], "doorbell"),
        "relative_rotary" => (Part::Dial, &TURNS[..], "button"),
        _ => return None,
    };
    Some(Told {
        part: Some(part),
        state: None,
        shown: json!({"device_class": class, "event_types": types}),
    })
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
            data: (text(button, "type") == "button").then(|| {
                json!({
                    "id": slugify(&format!("{} Button", name(device))),
                    "unique_id": id,
                    "type": event_type,
                    "subtype": button["metadata"]["control_id"],
                })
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
        data: Some(json!({
            "unique_id": id, "type": action, "subtype": direction,
            "duration": duration, "steps": steps,
        })),
        event_type: direction.to_owned(),
        details: attributes(&json!({"duration": duration, "steps": steps, "action": action})),
    })
}
