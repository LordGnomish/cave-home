// SPDX-License-Identifier: Apache-2.0
//! A house with Hue lamps: what its bridge knows, and the home that is
//! connected to it.

use super::bridge::TestBridge;
use super::support::{Scratch, TestError, within};
use crate::home::devices::Pace;
use crate::home::{HueConfig, HueDevices, HueStatus, Language, PairedBridge};
use cave_home_hub::{Home, HomeConfig, State};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration;

/// The rooms of the large house, each with an even share of the lamps.
pub const ROOMS: [&str; 8] = [
    "Kitchen",
    "Wohnzimmer",
    "Çocuk odası",
    "Bath",
    "Hall",
    "Büro",
    "Attic",
    "Garden",
];

/// What every bridge knows about itself.
pub fn bridge_itself() -> Value {
    json!({"id": "bridge", "type": "bridge", "bridge_id": "00005efffe005301"})
}

fn device(id: &str, name: &str, product: &str, services: &[(String, &str)]) -> Value {
    let services: Vec<Value> = services
        .iter()
        .map(|(id, kind)| json!({"rid": id, "rtype": kind}))
        .collect();
    json!({
        "id": id, "type": "device", "services": services,
        "metadata": {"name": name, "archetype": "sultan_bulb"},
        "product_data": {
            "model_id": "EX001", "manufacturer_name": "Example", "product_name": product,
            "product_archetype": "sultan_bulb", "certified": true, "software_version": "1.2.3",
        },
    })
}

fn radio(device: &str, number: u8) -> Value {
    json!({
        "id": format!("{device}-radio"), "type": "zigbee_connectivity",
        "owner": {"rid": device, "rtype": "device"}, "status": "connected",
        "mac_address": format!("00:00:5e:00:53:00:00:{number:02x}"),
    })
}

/// The lamp `number`, called `name`: the light `l<number>` of the device
/// `d<number>`, with every colour, off.
pub fn lamp(number: u8, name: &str) -> Vec<Value> {
    let (id, light) = (format!("d{number}"), format!("l{number}"));
    let services = [
        (light.clone(), "light"),
        (format!("{id}-radio"), "zigbee_connectivity"),
    ];
    vec![
        device(&id, name, "Colour lamp", &services),
        radio(&id, number),
        json!({
            "id": light, "type": "light", "owner": {"rid": id, "rtype": "device"},
            "metadata": {"name": name, "archetype": "sultan_bulb"}, "mode": "normal",
            "on": {"on": false}, "dimming": {"brightness": 100.0, "min_dim_level": 0.2},
            "color_temperature": {
                "mirek": 366, "mirek_valid": true,
                "mirek_schema": {"mirek_minimum": 153, "mirek_maximum": 500},
            },
            "color": {"xy": {"x": 0.4573, "y": 0.41}, "gamut_type": "C"},
            "dynamics": {"status": "none", "speed": 0.0, "speed_valid": false},
        }),
    ]
}

/// The room or zone (`kind`) `id` with its lamps together, `<id>-lamps`.
/// `children` are devices for a room and lights for a zone.
pub fn group(kind: &str, id: &str, name: &str, children: &[&str]) -> Vec<Value> {
    let child = if kind == "room" { "device" } else { "light" };
    let children: Vec<Value> = children
        .iter()
        .map(|child_id| json!({"rid": child_id, "rtype": child}))
        .collect();
    let together = format!("{id}-lamps");
    vec![
        json!({
            "id": id, "type": kind, "children": children,
            "services": [{"rid": together, "rtype": "grouped_light"}],
            "metadata": {"name": name, "archetype": "other"},
        }),
        json!({
            "id": together, "type": "grouped_light", "owner": {"rid": id, "rtype": kind},
            "on": {"on": false}, "dimming": {"brightness": 0.0},
        }),
    ]
}

/// `lamps` lamps in the rooms `rooms`, lamp 1 in the first of them, lamp 2 in
/// the second and so on.
pub fn house(lamps: u8, rooms: &[&str]) -> Vec<Value> {
    let mut known = vec![bridge_itself()];
    for number in 1..=lamps {
        known.extend(lamp(number, &format!("Lamp {number}")));
    }
    for (place, name) in (1..).zip(rooms) {
        let devices: Vec<String> = (place..=usize::from(lamps))
            .step_by(rooms.len())
            .map(|number| format!("d{number}"))
            .collect();
        let devices: Vec<&str> = devices.iter().map(String::as_str).collect();
        known.extend(group("room", &format!("r{place}"), name, &devices));
    }
    known
}

/// A motion sensor in the hall, a sensor at the front door and a switch with
/// two buttons.
pub fn sensors() -> Vec<Value> {
    let service = |name: &str, kind| (name.to_owned(), kind);
    vec![
        device(
            "s1",
            "Hall sensor",
            "Motion sensor",
            &[
                service("motion", "motion"),
                service("temperature", "temperature"),
                service("brightness", "light_level"),
                service("battery", "device_power"),
                service("s1-radio", "zigbee_connectivity"),
            ],
        ),
        radio("s1", 101),
        json!({
            "id": "motion", "type": "motion", "owner": {"rid": "s1", "rtype": "device"},
            "enabled": true, "motion": {
                "motion": false, "motion_valid": true,
                "motion_report": {"changed": "2026-12-23T09:00:00Z", "motion": false},
            },
        }),
        json!({
            "id": "temperature", "type": "temperature", "owner": {"rid": "s1", "rtype": "device"},
            "enabled": true, "temperature": {
                "temperature_report": {"changed": "2026-12-23T09:00:00Z", "temperature": 21.46},
            },
        }),
        json!({
            "id": "brightness", "type": "light_level", "owner": {"rid": "s1", "rtype": "device"},
            "enabled": true, "light": {
                "light_level_report": {"changed": "2026-12-23T09:00:00Z", "light_level": 20001},
            },
        }),
        json!({
            "id": "battery", "type": "device_power", "owner": {"rid": "s1", "rtype": "device"},
            "power_state": {"battery_level": 87, "battery_state": "normal"},
        }),
        device(
            "s2",
            "Front door",
            "Contact sensor",
            &[
                service("contact", "contact"),
                service("s2-radio", "zigbee_connectivity"),
            ],
        ),
        radio("s2", 102),
        json!({
            "id": "contact", "type": "contact", "owner": {"rid": "s2", "rtype": "device"},
            "enabled": true,
            "contact_report": {"changed": "2026-12-23T09:00:00Z", "state": "contact"},
        }),
        device(
            "s3",
            "Switch",
            "Dimmer switch",
            &[
                service("button1", "button"),
                service("button2", "button"),
                service("dial", "relative_rotary"),
                service("s3-radio", "zigbee_connectivity"),
            ],
        ),
        radio("s3", 103),
        json!({
            "id": "button1", "type": "button", "owner": {"rid": "s3", "rtype": "device"},
            "metadata": {"control_id": 1}, "button": {
                "button_report": {"updated": "2026-12-22T09:00:00Z", "event": "short_release"},
            },
        }),
        json!({
            "id": "button2", "type": "button", "owner": {"rid": "s3", "rtype": "device"},
            "metadata": {"control_id": 2}, "button": {},
        }),
        json!({
            "id": "dial", "type": "relative_rotary", "owner": {"rid": "s3", "rtype": "device"},
            "relative_rotary": {},
        }),
    ]
}

/// What newer bridges have besides: a camera with a bell at the door, that
/// lamps notice who moves in the kitchen, sensors that count as one, and a
/// place to watch films.
pub fn watched() -> Vec<Value> {
    let service = |name: &str, kind| (name.to_owned(), kind);
    let motion = |id: &str, kind: &str, owner: &str, owner_kind: &str| {
        json!({
            "id": id, "type": kind, "owner": {"rid": owner, "rtype": owner_kind},
            "enabled": true, "motion": {
                "motion_report": {"changed": "2026-12-23T09:00:00Z", "motion": false},
            },
        })
    };
    let level = |id: &str, owner: &str, owner_kind: &str| {
        json!({
            "id": id, "type": "grouped_light_level", "enabled": true,
            "owner": {"rid": owner, "rtype": owner_kind}, "light": {
                "light_level_report": {"changed": "2026-12-23T09:00:00Z", "light_level": 20001},
            },
        })
    };
    let sensors = json!([{"rid": "s1", "rtype": "device"}, {"rid": "c1", "rtype": "device"}]);
    vec![
        device(
            "c1",
            "Porch",
            "Video doorbell",
            &[
                service("camera", "camera_motion"),
                service("bell", "bell_button"),
                service("tamper", "tamper"),
            ],
        ),
        motion("camera", "camera_motion", "c1", "device"),
        json!({
            "id": "bell", "type": "bell_button", "owner": {"rid": "c1", "rtype": "device"},
            "metadata": {"control_id": 1}, "button": {},
        }),
        json!({
            "id": "tamper", "type": "tamper", "owner": {"rid": "c1", "rtype": "device"},
            "tamper_reports": [],
        }),
        json!({
            "id": "area", "type": "motion_area_configuration", "name": "At the stove",
            "group": {"rid": "r1", "rtype": "room"}, "participants": [], "health": "healthy",
            "services": [
                {"rid": "area-safe", "rtype": "security_area_motion"},
                {"rid": "area-easy", "rtype": "convenience_area_motion"},
            ],
            "enabled": true,
        }),
        motion(
            "area-safe",
            "security_area_motion",
            "area",
            "motion_area_configuration",
        ),
        motion(
            "area-easy",
            "convenience_area_motion",
            "area",
            "motion_area_configuration",
        ),
        json!({
            "id": "outside", "type": "service_group", "metadata": {"name": "Outside"},
            "children": sensors, "services": [],
        }),
        motion(
            "outside-motion",
            "grouped_motion",
            "outside",
            "service_group",
        ),
        level("outside-level", "outside", "service_group"),
        // Of a room with one lamp, and of the whole house: the bridge makes
        // these by itself.
        motion("r1-motion", "grouped_motion", "r1", "room"),
        level("r1-level", "r1", "room"),
        motion("home-motion", "grouped_motion", "home", "bridge_home"),
        json!({"id": "home", "type": "bridge_home", "children": sensors, "services": []}),
        json!({
            "id": "films", "type": "entertainment_configuration", "status": "inactive",
            "metadata": {"name": "Film night"}, "configuration_type": "screen",
            "channels": [], "light_services": [],
        }),
    ]
}

/// The bridge, the home and what connects them.
pub struct House {
    pub bridge: TestBridge,
    pub home: Home,
    pub devices: HueDevices,
    pub folder: Scratch,
}

/// The pace of the tests where they would have to wait for nothing else.
pub fn quick() -> Pace {
    Pace {
        first_pause: Duration::from_millis(20),
        longest_pause: Duration::from_millis(200),
        look_again: Duration::from_millis(200),
        look_for_bridges: Duration::from_millis(100),
        // Nobody is there, and nobody outside of this computer is asked.
        network: SocketAddr::from(([127, 0, 0, 1], 9)),
        listen: Duration::from_millis(20),
        ..Pace::default()
    }
}

impl House {
    /// Pair a home with a bridge that knows `resources`, start it and wait
    /// until everything is there.
    pub async fn start(resources: Vec<Value>) -> Result<Self, TestError> {
        Self::start_at(resources, quick()).await
    }

    pub async fn start_at(resources: Vec<Value>, pace: Pace) -> Result<Self, TestError> {
        let folder = Scratch::new()?;
        let bridge = TestBridge::start(resources).await?;
        bridge.behave(|manners| manners.pressed = true);
        within(PairedBridge::pair(folder.path(), &bridge.host())).await??;
        bridge.behave(|manners| manners.pressed = false);
        let home = Home::start(HomeConfig {
            data_dir: folder.path().to_owned(),
        })?;
        let devices = connect(&folder, &home, pace)?;
        let house = Self {
            bridge,
            home,
            devices,
            folder,
        };
        house
            .until("the bridge is connected", || {
                house.status() == HueStatus::Connected
            })
            .await?;
        Ok(house)
    }

    /// How it is with the bridge that was paired first.
    pub fn status(&self) -> HueStatus {
        let first = self.devices.bridges().into_iter().next();
        first.map_or(HueStatus::Stopped, |bridge| bridge.status)
    }

    /// Wait until `is_so`, or fail with `what`.
    pub async fn until(
        &self,
        what: &str,
        is_so: impl Fn() -> bool + Send + Sync,
    ) -> Result<(), TestError> {
        until(what, is_so).await
    }

    /// Wait until `entity_id` is in `state`.
    pub async fn is(&self, entity_id: &str, state: &str) -> Result<(), TestError> {
        until(&format!("{entity_id} is {state}"), || {
            self.home.states().is_state(entity_id, state)
        })
        .await
    }

    pub fn state(&self, entity_id: &str) -> Result<State, TestError> {
        let state = self.home.states().get(entity_id);
        state.ok_or_else(|| format!("there is no {entity_id}").into())
    }

    /// The value of the attribute `name`.
    pub fn attribute(&self, entity_id: &str, name: &str) -> Result<Value, TestError> {
        let state = self.state(entity_id)?;
        let value = state.attributes.get(name).cloned();
        value.ok_or_else(|| format!("{entity_id} has no {name}").into())
    }

    /// The name of the room `entity_id` is in.
    pub fn room(&self, entity_id: &str) -> Option<String> {
        self.home
            .entities()
            .area_of(entity_id)
            .map(|area| area.name)
    }

    /// Call a service of `light` for `data`.
    pub async fn light(&self, service: &str, data: Value) -> Result<(), TestError> {
        let services = self.home.services().clone();
        within(services.call("light", service, Some(data), None, false)).await??;
        Ok(())
    }

    pub async fn stop(self) -> Result<(), TestError> {
        within(self.devices.stop()).await?;
        within(self.home.stop()).await??;
        Ok(())
    }
}

/// Connect `home` with the bridge that has been paired in `folder`.
pub fn connect(folder: &Scratch, home: &Home, pace: Pace) -> Result<HueDevices, TestError> {
    let config = HueConfig {
        data_dir: folder.path().to_owned(),
        language: Language::English,
    };
    Ok(HueDevices::start_at(&config, home, pace)?)
}

pub async fn until(what: &str, is_so: impl Fn() -> bool + Send + Sync) -> Result<(), TestError> {
    let waiting = async {
        while !is_so() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    within(waiting)
        .await
        .map_err(|error| format!("{what}: {error}").into())
}
