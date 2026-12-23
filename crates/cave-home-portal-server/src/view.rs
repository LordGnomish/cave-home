// SPDX-License-Identifier: Apache-2.0
//! What the home knows and its devices report, in the words of the pages.
//!
//! The home core has the ids, states and attributes of Home Assistant; a tile
//! reads a few numbers and words of its own
//! (`cave_home_portal::viewmodel`). Everything is in the order of the ids,
//! which stay when somebody changes a name.

use cave_home_hub::{Home, State};
use cave_home_portal::area::{self, Area, Domain, Entity};
use cave_home_portal::viewmodel::EntityState;
use serde_json::Value;
use std::collections::HashMap;

/// The home at one moment.
pub struct View {
    pub home: area::Home,
    pub states: HashMap<String, EntityState>,
}

impl View {
    /// `home` as it is now. A device of a kind there is no tile for is left
    /// out.
    pub fn of(home: &Home) -> Self {
        let mut shown = area::Home::new();
        for room in home.areas().list() {
            let icon = room.icon.unwrap_or_default();
            shown.add_area(Area::new(room.id, room.name, icon));
        }
        let mut states = HashMap::new();
        for state in home.states().all(None) {
            if let Some((mut device, reported)) = tile(&state) {
                let room = home.entities().area_of(&device.id);
                device.area = room.map(|room| room.id);
                states.insert(device.id.clone(), reported);
                shown.add_entity(device);
            }
        }
        Self {
            home: shown,
            states,
        }
    }
}

/// Which rooms there are, and where every device is.
#[derive(PartialEq, Eq)]
pub struct Places {
    /// The id and the name of each room.
    rooms: Vec<(String, String)>,
    /// The id of each device, and that of its room.
    devices: Vec<(String, Option<String>)>,
}

/// The rooms of `home` as they are now.
pub fn places(home: &Home) -> Places {
    let rooms = home.areas().list().into_iter();
    let devices = home.entities().list().into_iter();
    Places {
        rooms: rooms.map(|room| (room.id, room.name)).collect(),
        devices: devices
            .map(|device| {
                let room = home.entities().area_of(&device.entity_id);
                (device.entity_id, room.map(|room| room.id))
            })
            .collect(),
    }
}

/// The device behind `state` and what it has reported, `None` if there is no
/// tile for its kind. The room is not in it.
pub fn tile(state: &State) -> Option<(Entity, EntityState)> {
    let domain = kind(&state.entity_id)?;
    let device = Entity::new(&state.entity_id, state.name(), domain, None::<String>);
    Some((device, reported(domain, state)))
}

/// The kind of tile for the device `id`.
pub fn kind(id: &str) -> Option<Domain> {
    match id.split_once('.')?.0 {
        "light" => Some(Domain::Light),
        "switch" => Some(Domain::Switch),
        "lock" => Some(Domain::Lock),
        "cover" => Some(Domain::Cover),
        "climate" => Some(Domain::Climate),
        "camera" => Some(Domain::Camera),
        "sensor" => Some(Domain::Sensor),
        "binary_sensor" => Some(Domain::BinarySensor),
        "scene" => Some(Domain::Scene),
        "media_player" => Some(Domain::MediaPlayer),
        _ => None,
    }
}

/// What a tile for `domain` reads of `state`.
fn reported(domain: Domain, state: &State) -> EntityState {
    let mut shown = EntityState::on_off(&state.state);
    let attribute = |name: &str| state.attributes.get(name);
    let number = |name: &str| attribute(name).and_then(Value::as_f64);
    let text = |name: &str| {
        let text = attribute(name).and_then(Value::as_str);
        text.filter(|text| !text.is_empty())
    };
    if let Some(class) = text("device_class") {
        shown = shown.with_string("device_class", class);
    }
    let (name, value) = match domain {
        Domain::Cover => ("position", number("current_position")),
        Domain::Climate => ("current_temperature", number("current_temperature")),
        // The state of a sensor is text. Home Assistant takes it for a number
        // if it has a unit or a state class (frontend 20260429.4,
        // src/common/number/format_number.ts, `isNumericFromAttributes`): the
        // version "14.10" stays as it is. Rust reads `nan` and `inf` as
        // numbers too.
        Domain::Sensor => {
            let is_measured = text("unit_of_measurement").or_else(|| text("state_class"));
            let value = state.state.parse().ok();
            let value = value.filter(|value: &f64| value.is_finite());
            ("value", is_measured.and(value))
        }
        _ => return shown,
    };
    if let Some(value) = value {
        shown = shown.with_number(name, value);
    }
    match text("unit_of_measurement") {
        Some(unit) if domain == Domain::Sensor => shown.with_string("unit", unit),
        _ => shown,
    }
}
