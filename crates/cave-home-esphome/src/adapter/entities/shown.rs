// SPDX-License-Identifier: Apache-2.0
//! How valves, texts, dates and times, updates, water heaters, alarms and media
//! players are: the modules
//! of these names in `components/esphome`, and `__init__.py` of the
//! components.

use super::degrees::{HOME, to_celsius};
use super::numbers::{finite, meant, number, round_to, whole};
use super::{assumed, on_off, set};
use crate::adapter::session::Version;
use crate::messages::{
    AlarmControlPanelStateResponse, DateStateResponse, DateTimeStateResponse,
    ListEntitiesAlarmControlPanelResponse, ListEntitiesMediaPlayerResponse,
    ListEntitiesTextResponse, ListEntitiesValveResponse, ListEntitiesWaterHeaterResponse,
    MediaPlayerStateResponse, TextStateResponse, TimeStateResponse, UpdateStateResponse,
    ValveStateResponse, WaterHeaterStateResponse,
};
use cave_home_hub::Attributes;
use chrono::{DateTime, NaiveDate, NaiveTime, SecondsFormat};
use serde_json::json;

/// The modes of a water heater, in the order of their numbers.
pub const HEATS: [&str; 7] = [
    "off",
    "eco",
    "electric",
    "performance",
    "high_demand",
    "heat_pump",
    "gas",
];

/// The word for `number`, if there is one.
fn word(words: &[&str], number: i32) -> Option<String> {
    let word = words.get(usize::try_from(number).ok()?)?;
    (!word.is_empty()).then(|| (*word).to_owned())
}

pub fn valve(
    listed: &ListEntitiesValveResponse,
    state: Option<&ValveStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    /// `ValveEntityFeature`
    const OPEN_AND_CLOSE: u8 = 1 | 2;
    const SET_POSITION: u8 = 4;
    const STOP: u8 = 8;
    let mut features = OPEN_AND_CLOSE;
    if listed.supports_position {
        features |= SET_POSITION;
    }
    if listed.supports_stop {
        features |= STOP;
    }
    set(attributes, "supported_features", json!(features));
    assumed(attributes, listed.assumed_state);
    let position = state.map(|is| whole(meant(is.position) * 100.0));
    let is_closed = if listed.supports_position {
        set(attributes, "current_position", json!(position));
        position.map(|position| position == 0)
    } else {
        state.map(|is| is.position == 0.0)
    };
    set(attributes, "is_closed", json!(is_closed));
    let word = match state?.current_operation {
        1 => "opening",
        2 => "closing",
        _ if is_closed? => "closed",
        _ => "open",
    };
    Some(word.to_owned())
}

pub fn text(
    listed: &ListEntitiesTextResponse,
    state: Option<&TextStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    let is_password = listed.mode == 1;
    let mode = if is_password { "password" } else { "text" };
    set(attributes, "mode", json!(mode));
    set(attributes, "min", json!(listed.min_length));
    set(attributes, "max", json!(listed.max_length));
    set(attributes, "pattern", json!(listed.pattern));
    // A state is on the page and in the history, and a password belongs in
    // neither. Home Assistant shows it.
    let state = state.filter(|is| !is.missing_state && !is_password)?;
    Some(state.state.clone())
}

pub fn date(state: Option<&DateStateResponse>) -> Option<String> {
    let state = state.filter(|is| !is.missing_state)?;
    let year = i32::try_from(state.year).ok()?;
    let day = NaiveDate::from_ymd_opt(year, state.month, state.day)?;
    Some(day.to_string())
}

pub fn time(state: Option<&TimeStateResponse>) -> Option<String> {
    let state = state.filter(|is| !is.missing_state)?;
    let time = NaiveTime::from_hms_opt(state.hour, state.minute, state.second)?;
    Some(time.to_string())
}

pub fn date_time(state: Option<&DateTimeStateResponse>) -> Option<String> {
    let state = state.filter(|is| !is.missing_state)?;
    let time = DateTime::from_timestamp(state.epoch_seconds.into(), 0)?;
    Some(time.to_rfc3339_opts(SecondsFormat::Secs, false))
}

pub fn update(state: Option<&UpdateStateResponse>, attributes: &mut Attributes) -> Option<String> {
    /// `UpdateEntityFeature`: it can be installed, shows how far it is, and
    /// says what is new.
    const FEATURES: u8 = 1 | 4 | 16;
    let state = state.filter(|is| !is.missing_state);
    let progress = state.filter(|is| is.in_progress && is.has_progress);
    let progress = progress.and_then(|is| finite(is.progress));
    for (name, value) in [
        ("auto_update", json!(false)),
        ("display_precision", json!(0)),
        ("in_progress", json!(state.map(|is| is.in_progress))),
        (
            "installed_version",
            json!(state.map(|is| &is.current_version)),
        ),
        ("latest_version", json!(state.map(|is| &is.latest_version))),
        ("release_summary", json!(null)),
        ("release_url", json!(state.map(|is| &is.release_url))),
        ("skipped_version", json!(null)),
        ("supported_features", json!(FEATURES)),
        ("title", json!(state.map(|is| &is.title))),
        (
            "update_percentage",
            json!(progress.map(|part| whole(part.trunc()))),
        ),
    ] {
        set(attributes, name, value);
    }
    let state = state?;
    Some(on_off(is_newer(
        &state.latest_version,
        &state.current_version,
    )))
}

/// Whether `latest` is a newer version than `current`. If one of them is not
/// made of numbers, any other one is. What is behind an underscore says from
/// which files it was made, and not which version it is.
fn is_newer(latest: &str, current: &str) -> bool {
    let [latest, current] =
        [latest, current].map(|version| version.split_once('_').map_or(version, |(it, _)| it));
    let numbers = |version: &str| -> Option<Vec<u32>> {
        let version = version.strip_prefix('v').unwrap_or(version);
        let mut numbers: Vec<u32> = version
            .split('.')
            .map(|part| part.parse().ok())
            .collect::<Option<_>>()?;
        // 1.10 is 1.10.0.
        while numbers.last() == Some(&0) {
            numbers.pop();
        }
        Some(numbers)
    };
    match (numbers(latest), numbers(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => latest != current,
    }
}

pub fn water_heater(
    listed: &ListEntitiesWaterHeaterResponse,
    state: Option<&WaterHeaterStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    /// `WaterHeaterFeature` in `model.py`
    const CAN_BE_AWAY: u32 = 1 << 3;
    const CAN_BE_OFF: u32 = 1 << 4;
    /// `WaterHeaterEntityFeature`
    const TARGET_TEMPERATURE: u8 = 1;
    const OPERATION_MODE: u8 = 2;
    const AWAY_MODE: u8 = 4;
    const ON_OFF: u8 = 8;
    /// `WaterHeaterStateFlag`
    const IS_AWAY: u32 = 1;

    // In tenths of a degree.
    let shown = |value: Option<f32>| {
        let value = value.and_then(finite);
        json!(value.map(|value| round_to(to_celsius(listed.temperature_unit, value), 1)))
    };
    let mode = state.and_then(|is| word(&HEATS, is.mode));
    let mut features = TARGET_TEMPERATURE;
    if !listed.supported_modes.is_empty() {
        features |= OPERATION_MODE;
        let modes = listed.supported_modes.iter();
        let modes: Vec<_> = modes.filter_map(|mode| word(&HEATS, *mode)).collect();
        set(attributes, "operation_list", json!(modes));
        set(attributes, "operation_mode", json!(mode));
    }
    if listed.supported_features & CAN_BE_AWAY != 0 {
        features |= AWAY_MODE;
        let is_away = state.is_some_and(|is| is.state & IS_AWAY != 0);
        set(attributes, "away_mode", json!(on_off(is_away)));
    }
    if listed.supported_features & CAN_BE_OFF != 0 {
        features |= ON_OFF;
    }
    if listed.target_temperature_step != 0.0 {
        let step = number(listed.target_temperature_step);
        set(attributes, "target_temp_step", step);
    }
    for (name, value) in [
        ("min_temp", shown(Some(listed.min_temperature))),
        ("max_temp", shown(Some(listed.max_temperature))),
        (
            "current_temperature",
            shown(state.map(|is| is.current_temperature)),
        ),
        ("temperature", shown(state.map(|is| is.target_temperature))),
        // Home Assistant does not read them from such a device either.
        ("target_temp_high", json!(null)),
        ("target_temp_low", json!(null)),
        ("supported_features", json!(features)),
        ("temperature_unit", json!(HOME)),
    ] {
        set(attributes, name, value);
    }
    mode
}

pub fn alarm(
    listed: &ListEntitiesAlarmControlPanelResponse,
    state: Option<&AlarmControlPanelStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    const STATES: [&str; 10] = [
        "disarmed",
        "armed_home",
        "armed_away",
        "armed_night",
        "armed_vacation",
        "armed_custom_bypass",
        "pending",
        "arming",
        "disarming",
        "triggered",
    ];
    /// The six features there are have the same numbers on both sides.
    const FEATURES: u32 = 0b11_1111;
    let format = listed.requires_code.then_some("number");
    set(attributes, "code_format", json!(format));
    set(
        attributes,
        "code_arm_required",
        json!(listed.requires_code_to_arm),
    );
    set(attributes, "changed_by", json!(null));
    let features = listed.supported_features & FEATURES;
    set(attributes, "supported_features", json!(features));
    word(&STATES, state?.state)
}

pub fn media_player(
    listed: &ListEntitiesMediaPlayerResponse,
    version: Version,
    state: Option<&MediaPlayerStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    /// Since this version a device says what it can. The numbers are those of
    /// Home Assistant (`MediaPlayerEntityFeature`).
    const HAS_FLAGS: Version = Version(1, 11);
    /// What all of them could before: play and announce media, look for it,
    /// stop, and set and mute the volume.
    const BEFORE: u32 = 1 << 9 | 1 << 20 | 1 << 17 | 1 << 12 | 1 << 2 | 1 << 3;
    /// Pause, and go on.
    const PAUSE: u32 = 1 | 1 << 14;
    // One that announces something plays.
    const STATES: [&str; 7] = ["", "idle", "playing", "paused", "playing", OFF, "on"];
    const OFF: &str = "off";
    let features = if version >= HAS_FLAGS {
        listed.feature_flags
    } else if listed.supports_pause {
        BEFORE | PAUSE
    } else {
        BEFORE
    };
    set(attributes, "supported_features", json!(features));
    let state = state?;
    let word = word(&STATES, state.state);
    if word.as_deref() != Some(OFF) {
        set(attributes, "is_volume_muted", json!(state.muted));
        set(attributes, "volume_level", number(state.volume));
    }
    word
}

#[cfg(test)]
mod tests {
    use super::{media_player, valve};
    use crate::adapter::session::Version;
    use crate::messages::{
        ListEntitiesMediaPlayerResponse, ListEntitiesValveResponse, ValveStateResponse,
    };
    use cave_home_hub::Attributes;
    use serde_json::json;

    /// The sums are those of `feature_flags_compat` in `model.py`.
    #[test]
    fn an_old_player_does_not_say_what_it_can() {
        for (minor, supports_pause, expected) in
            [(10, false, 1_184_268), (10, true, 1_200_653), (11, true, 5)]
        {
            let listed = ListEntitiesMediaPlayerResponse {
                supports_pause,
                feature_flags: 5,
                ..ListEntitiesMediaPlayerResponse::default()
            };
            let mut attributes = Attributes::new();
            media_player(&listed, Version(1, minor), None, &mut attributes);
            assert_eq!(attributes["supported_features"], json!(expected));
        }
    }

    /// Home Assistant looks at the whole percent.
    #[test]
    fn a_valve_that_is_hardly_open_is_closed() {
        let listed = ListEntitiesValveResponse {
            supports_position: true,
            ..ListEntitiesValveResponse::default()
        };
        let state = ValveStateResponse {
            position: 0.004,
            ..ValveStateResponse::default()
        };
        let shown = valve(&listed, Some(&state), &mut Attributes::new());
        assert_eq!(shown.as_deref(), Some("closed"));
    }

    #[test]
    fn a_valve_without_a_position_is_open_or_closed() {
        let listed = ListEntitiesValveResponse {
            assumed_state: true,
            ..ListEntitiesValveResponse::default()
        };
        for (position, word) in [(0.0, "closed"), (0.001, "open")] {
            let state = ValveStateResponse {
                position,
                ..ValveStateResponse::default()
            };
            let mut attributes = Attributes::new();
            let shown = valve(&listed, Some(&state), &mut attributes);
            assert_eq!(shown.as_deref(), Some(word));
            let expected = json!({
                "assumed_state": true, "is_closed": word == "closed", "supported_features": 3,
            });
            assert_eq!(json!(attributes), expected);
        }
    }
}
