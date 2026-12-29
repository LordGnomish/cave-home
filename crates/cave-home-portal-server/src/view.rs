// SPDX-License-Identifier: Apache-2.0
//! What the home knows and its devices report, in the words of the pages.
//!
//! The home core has the ids, states and attributes of Home Assistant; the
//! pages read a few numbers and words of their own
//! (`cave_home_portal::viewmodel`). Everything is in the order of the ids,
//! which stay when somebody changes a name.

use crate::changes::Changes;
use cave_home_hub::command::Code;
use cave_home_hub::{Clock, Home, State, color};
use cave_home_portal::alarm::Alarm;
use cave_home_portal::area::{self, Area, Domain, Entity, Unshown};
use cave_home_portal::moment::Moment;
use cave_home_portal::palette::Colour;
use cave_home_portal::viewmodel::{self, EntityState, OPENS, UNHEARD};
use serde_json::Value;
use std::collections::HashMap;
use time::OffsetDateTime;
use time::format_description::well_known::Iso8601;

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
                    name: state.name(),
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
    const DEVICES: [&str; 6] = [
        "humidifier",
        "lawn_mower",
        "siren",
        "vacuum",
        "valve",
        "water_heater",
    ];
    let domain = id.split_once('.').map(|(domain, _)| domain);
    domain.is_some_and(|domain| DEVICES.contains(&domain))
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
            let name = home.states().get(&id)?.name();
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
    let (mut device, mut reported) = tile(home, state)?;
    if let Some(room) = home.entities().area_of(&device.id) {
        device.area = Some(room.id);
        device.area_name = Some(room.name);
    }
    if device.domain == Domain::Sensor {
        let class = text(state, "device_class");
        let is_a_moment = class.is_some_and(|class| MOMENTS.contains(&class));
        let then = is_a_moment.then(|| OffsetDateTime::parse(&state.state, &Iso8601::DEFAULT));
        if let Some(Ok(then)) = then {
            reported = reported.with_moment(moment(home.clock(), then));
        }
    }
    if device.domain == Domain::Alarm {
        reported = reported.with_list("open", what_is_open(home));
    }
    Some((device, reported))
}

/// The classes of a sensor that says whether something is open that people can
/// come in by (`BinarySensorDeviceClass`).
const OPENINGS: [&str; 4] = ["door", "garage_door", "opening", "window"];

/// The same for a cover (`CoverDeviceClass`).
const DOORS: [&str; 4] = ["door", "garage", "gate", "window"];

/// Whether `state` is one of something that people can come in by, `None` for
/// everything else.
pub fn is_open(state: &State) -> Option<bool> {
    let class = text(state, "device_class")?;
    match kind(&state.entity_id)? {
        Domain::BinarySensor if OPENINGS.contains(&class) => Some(state.state == "on"),
        Domain::Cover if DOORS.contains(&class) => {
            Some(["open", "opening", "closing"].contains(&&*state.state))
        }
        _ => None,
    }
}

/// The names of the doors and windows that are open, each once: many a door has a
/// sensor and a motor.
fn what_is_open(home: &Home) -> Vec<String> {
    let mut names = Vec::new();
    for state in home.states().all(None) {
        let name = state.name();
        if is_open(&state) == Some(true) && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The moment `then` by `clock`.
pub fn moment(clock: &Clock, then: OffsetDateTime) -> Moment {
    let (now, then) = (clock.now(), clock.show(then));
    Moment {
        days_ago: (now.date() - then.date()).whole_days(),
        year: then.year(),
        month: then.month().into(),
        day: then.day(),
        hour: then.hour(),
        minute: then.minute(),
    }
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
        viewmodel::is_an_entrance(domain, &reported(domain, &state)).then(|| state.name())
    })
    .collect()
}

/// The kind of tile for the device `id`.
pub fn kind(id: &str) -> Option<Domain> {
    match id.split_once('.')?.0 {
        "light" => Some(Domain::Light),
        "switch" => Some(Domain::Switch),
        "fan" => Some(Domain::Fan),
        "lock" => Some(Domain::Lock),
        "cover" => Some(Domain::Cover),
        "climate" => Some(Domain::Climate),
        "camera" => Some(Domain::Camera),
        "sensor" => Some(Domain::Sensor),
        "binary_sensor" => Some(Domain::BinarySensor),
        "scene" => Some(Domain::Scene),
        "media_player" => Some(Domain::MediaPlayer),
        "alarm_control_panel" => Some(Domain::Alarm),
        _ => None,
    }
}

/// What the pages read of the `state` of a device of `domain`.
fn reported(domain: Domain, state: &State) -> EntityState {
    let mut shown = EntityState::on_off(&state.state);
    let text = |name: &str| text(state, name);
    if let Some(class) = text("device_class") {
        shown = shown.with_string("device_class", class);
    }
    let value = match domain {
        Domain::Light => return light(shown, state),
        Domain::Cover => return cover(shown, state),
        Domain::Lock => {
            let Some(format) = text("code_format") else {
                return shown;
            };
            let shown = shown.with_string("code_format", format);
            return match Code::suits(format, "") {
                Some(true) => shown.with_string("code_may_be_empty", "yes"),
                _ => shown,
            };
        }
        Domain::Climate => return thermostat(shown, state),
        Domain::Fan => return fan(shown, state),
        Domain::MediaPlayer => return player(shown, state),
        Domain::Alarm => {
            let shown = with_numbers(
                shown,
                state,
                &[("supported_features", "supported_features")],
            );
            let shown = with_texts(shown, state, &["code_format"]);
            // As for the service: it needs one unless it says that it does not.
            return match state.attributes.get("code_arm_required") {
                Some(Value::Bool(false)) => shown,
                _ => shown.with_string("code_arm_required", "yes"),
            };
        }
        // The state of a sensor is text. Home Assistant takes it for a number
        // if it has a unit, a state class, or a class of something that is
        // measured (frontend, src/common/entity/compute_state_display.ts): the
        // version "14.10" stays as it is.
        Domain::Sensor => {
            let class = text("device_class").filter(|class| !NO_NUMBER.contains(class));
            let is_measured = text("unit_of_measurement").or_else(|| text("state_class"));
            let is_measured = is_measured.or(class).is_some();
            let value: Option<f64> = state.state.parse().ok().filter(|_| is_measured);
            if value.is_some_and(|value| !value.is_finite()) {
                // `nan` or `inf`: a thermometer that has lost its probe.
                return EntityState::on_off("unknown");
            }
            value
        }
        _ => return shown,
    };
    if let Some(value) = value {
        shown = shown.with_number("value", value);
    }
    match text("unit_of_measurement") {
        Some(unit) => shown.with_string("unit", unit),
        None => shown,
    }
}

/// The classes of a sensor that says when something was or will be
/// (`SENSOR_TIMESTAMP_DEVICE_CLASSES`, frontend, src/data/sensor.ts).
const MOMENTS: [&str; 2] = ["timestamp", "uptime"];

/// The classes of a sensor that says no number. All others do
/// (`NON_NUMERIC_DEVICE_CLASSES`, `homeassistant/components/sensor/const.py`).
const NO_NUMBER: [&str; 4] = ["date", "enum", "timestamp", "uptime"];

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

/// `shown` with those of `names` that are true in `state`.
fn with_flags(shown: EntityState, state: &State, names: &[&str]) -> EntityState {
    let is_true = |name: &&&str| state.attributes.get(**name) == Some(&Value::Bool(true));
    let names = names.iter().filter(is_true);
    names.fold(shown, |shown, name| shown.with_string(name, "yes"))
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
        ("open_tilt_position", "open_tilt_position"),
        ("supported_features", "supported_features"),
    ];
    let shown = with_numbers(shown, state, &numbers);
    let shut = state.attributes.get("closed_tilt_positions");
    let shut = shut.and_then(Value::as_array).into_iter().flatten();
    let shut = shut.filter_map(Value::as_f64).map(|at| at.to_string());
    let shown = shown.with_list("closed_tilt_positions", shut);
    with_flags(shown, state, &["assumed_state"])
}

/// How fast a fan is, and what it can do.
fn fan(shown: EntityState, state: &State) -> EntityState {
    let numbers = ["percentage", "percentage_step", "supported_features"];
    let shown = with_numbers(shown, state, &numbers.map(|name| (name, name)));
    let shown = with_texts(shown, state, &["preset_mode"]);
    with_lists(shown, state, &["preset_modes"])
}

/// What plays, how loud and from where, and what a player can do.
fn player(shown: EntityState, state: &State) -> EntityState {
    let numbers = ["volume_level", "supported_features"];
    let shown = with_numbers(shown, state, &numbers.map(|name| (name, name)));
    let texts = [
        "source",
        "media_title",
        "media_content_type",
        "media_artist",
        "media_playlist",
        "media_series_title",
        "media_channel",
        "app_name",
    ];
    let shown = with_texts(shown, state, &texts);
    let shown = with_lists(shown, state, &["source_list"]);
    with_flags(shown, state, &["is_volume_muted", "assumed_state"])
}

#[cfg(test)]
mod tests {
    use super::placed;
    use crate::testing::{Hub, TestResult};
    use cave_home_hub::{NewEntity, TestClock};
    use cave_home_portal::label::Lang;
    use cave_home_portal::viewmodel;
    use serde_json::json;
    use time::macros::datetime;

    /// The home writes moments in UTC, for programs. The tile has the clock of the
    /// home.
    #[test]
    fn a_moment_goes_by_the_clock_of_the_home() -> TestResult {
        // It is half past midnight in Berlin.
        let hands = TestClock::at(datetime!(2026-12-23 23:30 UTC));
        let hub = Hub::by_the_clock(hands.clock().in_zone("Europe/Berlin")?)?;
        let sensor = hub.home.add_entity(
            NewEntity {
                platform: "test".to_owned(),
                unique_id: "copy".to_owned(),
                domain: "sensor".to_owned(),
                name: "Last backup".to_owned(),
                device: None,
            },
            None,
        )?;
        for (class, state, says) in [
            ("timestamp", "2026-12-23T23:10:00+00:00", "0:10"),
            (
                "timestamp",
                "2026-12-23T22:59:59.123456+00:00",
                "Yesterday, 23:59",
            ),
            ("uptime", "2026-12-24T23:00:00Z", "Tomorrow, 0:00"),
            (
                "timestamp",
                "2026-12-20T21:00:00-02:00",
                "21 December, 0:00",
            ),
            ("timestamp", "unknown", "Unknown"),
            // Without a zone nobody knows when that is.
            ("timestamp", "2026-12-23T23:10:00", "2026-12-23T23:10:00"),
            // A text may look like one.
            (
                "enum",
                "2026-12-23T23:10:00+00:00",
                "2026-12-23T23:10:00+00:00",
            ),
        ] {
            let attributes = serde_json::from_value(json!({ "device_class": class }))?;
            hub.home.report(&sensor, state, attributes)?;
            let state = hub.home.states().get(&sensor).ok_or("it is gone")?;
            let (device, reported) = placed(&hub.home, &state).ok_or("no tile")?;
            let tile = viewmodel::tile(&device, &reported, Lang::En);
            assert_eq!(tile.status, says, "{class} {}", state.state);
        }
        Ok(())
    }
}
