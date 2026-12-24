// SPDX-License-Identifier: Apache-2.0
//! What the home knows and its devices report, in the words of the pages.
//!
//! The home core has the ids, states and attributes of Home Assistant; the
//! pages read a few numbers and words of their own
//! (`cave_home_portal::viewmodel`). Everything is in the order of the ids,
//! which stay when somebody changes a name.

use crate::changes::Changes;
use cave_home_hub::{Home, State, color};
use cave_home_portal::alarm::Alarm;
use cave_home_portal::area::{self, Area, Domain, Entity, Unshown};
use cave_home_portal::palette::Colour;
use cave_home_portal::viewmodel::{self, EntityState, OPENS, UNHEARD};
use serde_json::Value;
use std::collections::HashMap;

/// The home at one moment.
pub struct View {
    pub home: area::Home,
    pub states: HashMap<String, EntityState>,
}

impl View {
    /// `home` as it is now. Of a device of a kind there is no tile for it has the
    /// name.
    pub fn of(home: &Home) -> Self {
        let mut shown = area::Home::new();
        for room in rooms(home) {
            shown.add_area(room);
        }
        let mut states = HashMap::new();
        for state in home.states().all(None) {
            if let Some((device, reported)) = placed(home, &state) {
                states.insert(device.id.clone(), reported);
                shown.add_entity(device);
            } else if is_a_device(&state.entity_id) {
                let room = home.entities().area_of(&state.entity_id);
                shown.add_unshown(Unshown {
                    name: state.name().to_owned(),
                    room: room.map(|room| room.name),
                });
            }
        }
        Self {
            home: shown,
            states,
        }
    }

    /// The same with a note at what has said nothing since the home was started.
    pub fn with(mut self, changes: &Changes) -> Self {
        for device in self.home.entities() {
            if let Some(state) = self.states.remove(&device.id) {
                let noted = noted(device, state, changes);
                self.states.insert(device.id.clone(), noted);
            }
        }
        self
    }
}

/// Whether `id` is that of something that stands in a home and has no tile. What
/// is not a device, such as a rule, and what is a part of one, such as a button,
/// is nothing that anybody misses.
fn is_a_device(id: &str) -> bool {
    const DEVICES: [&str; 8] = [
        "alarm_control_panel",
        "fan",
        "humidifier",
        "lawn_mower",
        "siren",
        "vacuum",
        "valve",
        "water_heater",
    ];
    let domain = id.split_once('.').map(|(domain, _)| domain);
    kind(id).is_none() && domain.is_some_and(|domain| DEVICES.contains(&domain))
}

/// `state` of `device`, with a note if that has said nothing since the home was
/// started. A scene has nothing to say.
pub fn noted(device: &Entity, state: EntityState, changes: &Changes) -> EntityState {
    if device.domain == Domain::Scene || changes.has_heard(&device.id) {
        state
    } else {
        state.with_string(UNHEARD, "yes")
    }
}

/// What is dangerous at this moment, for every page.
pub fn alarms(home: &Home, changes: &Changes) -> Vec<Alarm> {
    let dangers = changes.dangers().into_iter();
    dangers
        .filter_map(|(id, danger)| {
            let name = home.states().get(&id)?.name().to_owned();
            let room = home.entities().area_of(&id).map(|room| room.name);
            Some(Alarm {
                danger,
                id,
                name,
                room,
            })
        })
        .collect()
}

/// The rooms of `home`, in the order of their ids.
pub fn rooms(home: &Home) -> Vec<Area> {
    let rooms = home.areas().list().into_iter();
    rooms
        .map(|room| Area::new(room.id, room.name, room.icon.unwrap_or_default()))
        .collect()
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

/// [`tile`] with the room of the device, for a page.
pub fn placed(home: &Home, state: &State) -> Option<(Entity, EntityState)> {
    let (mut device, reported) = tile(home, state)?;
    if let Some(room) = home.entities().area_of(&device.id) {
        device.area = Some(room.id);
        device.area_name = Some(room.name);
    }
    Some((device, reported))
}

/// The device behind `state` and what it has reported, `None` if there is no
/// tile for its kind. The room is not in it.
pub fn tile(home: &Home, state: &State) -> Option<(Entity, EntityState)> {
    let domain = kind(&state.entity_id)?;
    let device = Entity::new(&state.entity_id, state.name(), domain, None::<String>);
    let mut reported = reported(domain, state);
    if domain == Domain::Scene {
        reported = reported.with_list(OPENS, lets_in(home, state));
    }
    Some((device, reported))
}

/// The names of what people come in by and `scene` opens.
fn lets_in(home: &Home, scene: &State) -> Vec<String> {
    let opens = scene.attributes.get("opens").and_then(Value::as_array);
    let ids = opens.into_iter().flatten().filter_map(Value::as_str);
    ids.filter_map(|id| {
        let domain = kind(id)?;
        let state = home.states().get(id)?;
        viewmodel::is_an_entrance(domain, &reported(domain, &state))
            .then(|| state.name().to_owned())
    })
    .collect()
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

/// What the pages read of the `state` of a device of `domain`.
fn reported(domain: Domain, state: &State) -> EntityState {
    let mut shown = EntityState::on_off(&state.state);
    let number = |name: &str| state.attributes.get(name).and_then(Value::as_f64);
    let text = |name: &str| text(state, name);
    if let Some(class) = text("device_class") {
        shown = shown.with_string("device_class", class);
    }
    let (name, value) = match domain {
        Domain::Light => return light(shown, state),
        Domain::Cover => return cover(shown, state),
        Domain::Lock => {
            return match text("code_format") {
                Some(format) => shown.with_string("code_format", format),
                None => shown,
            };
        }
        Domain::Climate => return thermostat(shown, state),
        Domain::MediaPlayer => ("supported_features", number("supported_features")),
        // The state of a sensor is text. Home Assistant takes it for a number
        // if it has a unit or a state class (frontend 20260429.4,
        // src/common/number/format_number.ts, `isNumericFromAttributes`): the
        // version "14.10" stays as it is.
        Domain::Sensor => {
            let is_measured = text("unit_of_measurement").or_else(|| text("state_class"));
            let value: Option<f64> = is_measured.and_then(|_| state.state.parse().ok());
            if value.is_some_and(|value| !value.is_finite()) {
                // `nan` or `inf`: a thermometer that has lost its probe.
                return EntityState::on_off("unknown");
            }
            ("value", value)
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

fn text<'s>(state: &'s State, name: &str) -> Option<&'s str> {
    let text = state.attributes.get(name)?.as_str()?;
    (!text.is_empty()).then_some(text)
}

/// `shown` with the numbers of `state` that have one of these `names`: what
/// they are called there, and on the pages.
fn with_numbers(shown: EntityState, state: &State, names: &[(&str, &str)]) -> EntityState {
    names.iter().fold(shown, |shown, (theirs, ours)| {
        match state.attributes.get(*theirs).and_then(Value::as_f64) {
            Some(number) => shown.with_number(ours, number),
            None => shown,
        }
    })
}

/// `shown` with the texts of `state` that have one of these `names`.
fn with_texts(shown: EntityState, state: &State, names: &[&str]) -> EntityState {
    names
        .iter()
        .fold(shown, |shown, name| match text(state, name) {
            Some(text) => shown.with_string(name, text),
            None => shown,
        })
}

/// `shown` with the lists of texts of `state` that have one of these `names`.
fn with_lists(shown: EntityState, state: &State, names: &[&str]) -> EntityState {
    names.iter().fold(shown, |shown, name| {
        let list = state.attributes.get(*name).and_then(Value::as_array);
        let list = list.into_iter().flatten().filter_map(Value::as_str);
        shown.with_list(name, list)
    })
}

/// How a light shines, and what it can do.
fn light(shown: EntityState, state: &State) -> EntityState {
    let numbers = [
        "brightness",
        "color_temp_kelvin",
        "min_color_temp_kelvin",
        "max_color_temp_kelvin",
        "supported_features",
    ];
    let shown = with_numbers(shown, state, &numbers.map(|name| (name, name)));
    let shown = with_texts(shown, state, &["color_mode", "effect"]);
    let shown = with_lists(shown, state, &["supported_color_modes", "effect_list"]);
    match colour(state) {
        Some(colour) => shown.with_string("colour", &colour.to_string()),
        None => shown,
    }
}

/// How warm it is, how warm it is to be, and what a thermostat can do.
fn thermostat(shown: EntityState, state: &State) -> EntityState {
    let numbers = [
        "current_temperature",
        "temperature",
        "target_temp_low",
        "target_temp_high",
        "min_temp",
        "max_temp",
        "target_temp_step",
        "supported_features",
    ];
    let shown = with_numbers(shown, state, &numbers.map(|name| (name, name)));
    let shown = with_texts(shown, state, &["hvac_action", "preset_mode", "fan_mode"]);
    with_lists(shown, state, &["hvac_modes", "preset_modes", "fan_modes"])
}

/// The colour a light shows, `None` if it says none. It may say it in any of
/// the ways there are, and one is enough.
fn colour(state: &State) -> Option<Colour> {
    let numbers = |name: &str| -> Option<Vec<f64>> {
        let list = state.attributes.get(name)?.as_array()?;
        list.iter().map(Value::as_f64).collect()
    };
    if let Some([red, green, blue]) = numbers("rgb_color").as_deref() {
        // Written and read, because a cast would say nothing about what is
        // beyond.
        let byte = |value: &f64| format!("{value:.0}").parse().ok();
        return Some(Colour::new(byte(red)?, byte(green)?, byte(blue)?));
    }
    let (red, green, blue) = match (
        numbers("hs_color").as_deref(),
        numbers("xy_color").as_deref(),
    ) {
        (Some([hue, saturation]), _) => color::hs_to_rgb(*hue, *saturation),
        (_, Some([x, y])) => color::xy_to_rgb(*x, *y),
        _ => return None,
    };
    Some(Colour::new(red, green, blue))
}

/// How far a cover is open, and what it can do.
fn cover(shown: EntityState, state: &State) -> EntityState {
    let numbers = [
        ("current_position", "position"),
        ("current_tilt_position", "tilt_position"),
        ("supported_features", "supported_features"),
    ];
    let shown = with_numbers(shown, state, &numbers);
    if state.attributes.get("assumed_state") == Some(&Value::Bool(true)) {
        return shown.with_string("assumed_state", "yes");
    }
    shown
}
