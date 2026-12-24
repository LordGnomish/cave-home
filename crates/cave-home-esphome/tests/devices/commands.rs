// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a device: covers, locks, heating, fans, buttons,
//! numbers and selections, by the services of Home Assistant.

use crate::node::{Node, Setup};
use crate::support::{Changes, Hub, Scratch, TestError, TestResult, at};
use cave_home_esphome::messages::*;
use serde_json::{Value, json};

fn setup() -> Setup {
    Setup::new("garage-node", "Garage", "00:00:5E:00:53:26")
}

/// A home with one device, which has said how it is.
async fn started(scratch: &Scratch, setup: Setup) -> Result<(Hub, Node), TestError> {
    let node = setup.plug_in().await?;
    let hub = Hub::start(scratch, vec![at(&node)])?;
    node.is_heard().await?;
    Ok((hub, node))
}

const DOOR: &str = "cover.garage_door";

fn door() -> ListEntitiesCoverResponse {
    ListEntitiesCoverResponse {
        key: 1,
        object_id: "door".into(),
        name: "Door".into(),
        device_class: "garage".into(),
        supports_position: true,
        supports_stop: true,
        ..ListEntitiesCoverResponse::default()
    }
}

fn moves(position: f32, current_operation: i32) -> CoverStateResponse {
    CoverStateResponse {
        key: 1,
        position,
        current_operation,
        ..Default::default()
    }
}

fn to(position: f32) -> CoverCommandRequest {
    CoverCommandRequest {
        key: 1,
        has_position: true,
        position,
        ..Default::default()
    }
}

#[tokio::test]
async fn a_garage_door_opens_and_closes() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, mut node) = started(&scratch, setup().with(&door()).being(&moves(0.0, 0))).await?;
    hub.until_it_is(DOOR, "closed").await?;
    assert_eq!(
        hub.attributes(DOOR),
        json!({
            "current_position": 0, "device_class": "garage", "is_closed": true,
            "supported_features": 15,
        })
    );
    let mut changes = Changes::of(&hub.home);
    hub.call("cover.open_cover", DOOR, json!({})).await?;
    assert_eq!(node.is_told::<CoverCommandRequest>().await?, to(1.0));
    hub.until_it_is(DOOR, "open").await?;
    node.says(&moves(0.63, 2));
    hub.until_it_is(DOOR, "closing").await?;
    assert_eq!(hub.attributes(DOOR)["current_position"], json!(63));
    node.says(&moves(0.0, 1));
    hub.until_it_is(DOOR, "opening").await?;
    assert_eq!(changes.so_far(DOOR), ["open", "closing", "opening"]);

    for (service, data, expected) in [
        (
            "cover.set_cover_position",
            json!({ "position": 37 }),
            to(0.37),
        ),
        (
            "cover.set_cover_position",
            json!({ "position": "50" }),
            to(0.5),
        ),
        ("cover.close_cover", json!({}), to(0.0)),
        (
            "cover.stop_cover",
            json!({}),
            CoverCommandRequest {
                key: 1,
                stop: true,
                ..Default::default()
            },
        ),
    ] {
        hub.call(service, DOOR, data).await?;
        assert_eq!(
            node.is_told::<CoverCommandRequest>().await?,
            expected,
            "{service}"
        );
    }
    hub.stop().await
}

/// One button at the wall: stop what moves, open what is closed, close what is
/// open, and turn round what has been stopped.
#[tokio::test]
async fn one_button_is_enough_for_a_door() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, mut node) = started(&scratch, setup().with(&door())).await?;
    let stop = CoverCommandRequest {
        key: 1,
        stop: true,
        ..Default::default()
    };
    for (state, shown, expected) in [
        (moves(0.0, 0), "closed", to(1.0)),
        (moves(1.0, 0), "open", to(0.0)),
        (moves(0.2, 1), "opening", stop.clone()),
        (moves(0.5, 0), "open", to(0.0)),
        (moves(0.5, 2), "closing", stop),
        (moves(0.4, 0), "open", to(1.0)),
    ] {
        node.says(&state);
        hub.until_it_is(DOOR, shown).await?;
        hub.until("the position", |hub| {
            let position = &hub.attributes(DOOR)["current_position"];
            position.as_f64() == Some(f64::from((state.position * 100.0).round()))
        })
        .await?;
        hub.call("cover.toggle", DOOR, json!({})).await?;
        assert_eq!(
            node.is_told::<CoverCommandRequest>().await?,
            expected,
            "{state:?}"
        );
        // It does something else than it was told.
        node.says(&moves(0.9, 1));
        node.says(&state);
        node.says(&moves(state.position, 0));
    }
    hub.stop().await
}

#[tokio::test]
async fn a_blind_has_slats() -> TestResult {
    let scratch = Scratch::new()?;
    let blind = ListEntitiesCoverResponse {
        supports_position: false,
        supports_stop: false,
        supports_tilt: true,
        assumed_state: true,
        device_class: "blind".into(),
        ..door()
    };
    let (hub, mut node) = started(&scratch, setup().with(&blind)).await?;
    node.says(&CoverStateResponse {
        position: 1.0,
        tilt: 0.25,
        ..moves(1.0, 0)
    });
    hub.until_it_is(DOOR, "open").await?;
    assert_eq!(
        hub.attributes(DOOR),
        json!({
            "assumed_state": true, "current_tilt_position": 25, "device_class": "blind",
            "is_closed": false, "supported_features": 179,
        })
    );
    let tilt = |tilt| CoverCommandRequest {
        key: 1,
        has_tilt: true,
        tilt,
        ..Default::default()
    };
    for (service, data, expected) in [
        ("cover.toggle_cover_tilt", json!({}), tilt(0.0)),
        ("cover.toggle_cover_tilt", json!({}), tilt(1.0)),
        (
            "cover.set_cover_tilt_position",
            json!({ "tilt_position": 70 }),
            tilt(0.7),
        ),
        ("cover.close_cover_tilt", json!({}), tilt(0.0)),
        ("cover.open_cover_tilt", json!({}), tilt(1.0)),
    ] {
        hub.call(service, DOOR, data).await?;
        let command = node.is_told::<CoverCommandRequest>().await?;
        assert_eq!(command, expected, "{service}");
        let shown = f64::from((command.tilt * 100.0).round());
        hub.until("the slats", |hub| {
            hub.attributes(DOOR)["current_tilt_position"].as_f64() == Some(shown)
        })
        .await?;
    }
    for service in ["cover.stop_cover", "cover.stop_cover_tilt"] {
        let refused = hub.refused(service, DOOR, json!({})).await?;
        assert!(refused.contains("the device cannot do that"), "{refused}");
    }
    let refused = hub
        .refused("cover.set_cover_position", DOOR, json!({ "position": 1 }))
        .await?;
    assert!(refused.contains("the device cannot do that"), "{refused}");
    assert_eq!(node.commands_left(), 0);
    hub.stop().await
}

/// The slats of newer blinds stop on their way, and the blind goes on.
#[tokio::test]
async fn slats_that_stop() -> TestResult {
    let scratch = Scratch::new()?;
    let blind = ListEntitiesCoverResponse {
        supports_tilt: true,
        supports_stop_tilt: true,
        ..door()
    };
    let (hub, mut node) = started(&scratch, setup().with(&blind).being(&moves(1.0, 0))).await?;
    hub.until_it_is(DOOR, "open").await?;
    let features = hub.attributes(DOOR)["supported_features"].clone();
    assert_eq!(features, json!(255));
    for (service, stop, stop_tilt) in [
        ("cover.stop_cover_tilt", false, true),
        ("cover.stop_cover", true, false),
    ] {
        hub.call(service, DOOR, json!({})).await?;
        let expected = CoverCommandRequest {
            key: 1,
            stop,
            stop_tilt,
            ..Default::default()
        };
        assert_eq!(node.is_told::<CoverCommandRequest>().await?, expected);
    }
    hub.stop().await
}

/// What a service does not take is an error, and nobody has been asked.
#[tokio::test]
async fn a_call_with_something_wrong_does_nothing() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, node) = started(&scratch, with_a_fan()).await?;
    let speed = "fan.set_percentage";
    let to = |percentage: Value| json!({ "percentage": percentage });
    let (range, number) = ("takes 0 to 100 for", "takes a whole number for");
    for (service, id, data, why) in [
        (speed, FAN, json!({}), "needs a `percentage`"),
        (speed, FAN, to(json!(101)), range),
        (speed, FAN, to(json!(-1)), range),
        (speed, FAN, to(json!("fast")), number),
        (
            "fan.turn_on",
            FAN,
            json!({ "speed": 1 }),
            "does not take `speed`",
        ),
        ("fan.turn_on", "fan", json!({}), "which is no entity id"),
    ] {
        let refused = hub.refused(service, id, data).await?;
        assert!(refused.contains(why), "{refused}");
    }
    let services = hub.home.services();
    let refused = services.call("fan", "turn_on", None, None, false).await;
    let refused = refused.err().ok_or("nobody is asked")?.to_string();
    assert!(refused.contains("needs an `entity_id`"), "{refused}");
    // Nobody has such a fan, and nobody is asked in the place of it.
    hub.call("fan.turn_on", "fan.barn", json!({})).await?;
    hub.call("fan.turn_on", "none", json!({})).await?;
    hub.call("lock.unlock", FAN, json!({})).await?;
    assert_eq!(node.commands_left(), 0);
    hub.stop().await
}

#[tokio::test]
async fn a_lock() -> TestResult {
    let scratch = Scratch::new()?;
    let gate = ListEntitiesLockResponse {
        key: 1,
        object_id: "gate".into(),
        name: "Gate".into(),
        supports_open: true,
        ..ListEntitiesLockResponse::default()
    };
    let vault = ListEntitiesLockResponse {
        key: 2,
        object_id: "vault".into(),
        name: "Vault".into(),
        requires_code: true,
        code_format: "^[0-9]+$".into(),
        ..ListEntitiesLockResponse::default()
    };
    // It wants a code and does not say what it looks like.
    let safe = ListEntitiesLockResponse {
        key: 3,
        object_id: "safe".into(),
        name: "Safe".into(),
        code_format: String::new(),
        ..vault.clone()
    };
    let setup = setup().with(&gate).with(&vault).with(&safe);
    let (hub, mut node) = started(&scratch, setup).await?;
    let refused = hub.refused("lock.unlock", "lock.garage_safe", json!({}));
    let refused = refused.await?;
    assert!(refused.contains("the device needs its code"), "{refused}");
    let (gate, vault) = ("lock.garage_gate", "lock.garage_vault");
    for (number, state) in [
        (1, "locked"),
        (2, "unlocked"),
        (3, "jammed"),
        (4, "locking"),
        (5, "unlocking"),
        (0, "unknown"),
        (7, "unlocked"),
    ] {
        node.says(&LockStateResponse {
            key: 1,
            state: number,
            device_id: 0,
        });
        hub.until_it_is(gate, state).await?;
    }
    assert_eq!(hub.attributes(gate), json!({ "supported_features": 1 }));
    let expected = json!({ "supported_features": 0, "code_format": "^[0-9]+$" });
    assert_eq!(hub.attributes(vault), expected);
    let told = |key, command| LockCommandRequest {
        key,
        command,
        ..Default::default()
    };
    for (service, command) in [("lock.lock", 1), ("lock.unlock", 0), ("lock.open", 2)] {
        hub.call(service, gate, json!({})).await?;
        assert_eq!(
            node.is_told::<LockCommandRequest>().await?,
            told(1, command)
        );
    }
    let refused = hub.refused("lock.unlock", vault, json!({})).await?;
    assert!(
        refused.contains("needs a `code` that suits it"),
        "{refused}"
    );
    let refused = hub
        .refused("lock.open", vault, json!({ "code": "2580" }))
        .await?;
    assert!(refused.contains("the device cannot do that"), "{refused}");
    // A file may have the code without quotes.
    for code in [json!("2580"), json!(2580)] {
        hub.call("lock.unlock", vault, json!({ "code": code }))
            .await?;
        let expected = LockCommandRequest {
            has_code: true,
            code: "2580".into(),
            ..told(2, 0)
        };
        assert_eq!(node.is_told::<LockCommandRequest>().await?, expected);
    }
    hub.stop().await
}

const HEATING: &str = "climate.garage_heating";

/// Heating that can do nearly everything, and has one temperature.
fn heating() -> ListEntitiesClimateResponse {
    ListEntitiesClimateResponse {
        key: 1,
        object_id: "heating".into(),
        name: "Heating".into(),
        supported_modes: vec![0, 3, 6],
        visual_min_temperature: 5.0,
        visual_max_temperature: 30.0,
        visual_target_temperature_step: 0.5,
        visual_current_temperature_step: 0.1,
        supported_fan_modes: vec![2, 3],
        supported_custom_fan_modes: vec!["Whisper".into()],
        supported_swing_modes: vec![0, 1],
        supported_presets: vec![1, 2],
        supported_custom_presets: vec!["Guests".into()],
        visual_min_humidity: 30.0,
        visual_max_humidity: 70.0,
        // The temperature and the humidity there are, a humidity to reach, and
        // what it does.
        feature_flags: 1 | 8 | 16 | 32,
        ..ListEntitiesClimateResponse::default()
    }
}

fn warm() -> ClimateStateResponse {
    ClimateStateResponse {
        key: 1,
        mode: 3,
        current_temperature: 19.04,
        target_temperature: 21.5,
        action: 3,
        fan_mode: 2,
        swing_mode: 1,
        custom_preset: "Guests".into(),
        current_humidity: 45.4,
        target_humidity: 50.0,
        ..ClimateStateResponse::default()
    }
}

#[tokio::test]
async fn heating_shows_what_it_does() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, node) = started(&scratch, setup().with(&heating()).being(&warm())).await?;
    hub.until_it_is(HEATING, "heat").await?;
    let mut expected = json!({
        "hvac_modes": ["off", "heat", "auto"], "hvac_action": "heating",
        "min_temp": 5.0, "max_temp": 30.0, "target_temp_step": 0.5,
        "current_temperature": 19.0, "temperature": 21.5,
        "min_humidity": 30, "max_humidity": 70, "current_humidity": 45, "humidity": 50,
        "fan_modes": ["auto", "low", "Whisper"], "fan_mode": "auto",
        "swing_modes": ["off", "both"], "swing_mode": "both",
        "preset_modes": ["home", "away", "Guests"], "preset_mode": "Guests",
        "supported_features": 445, "temperature_unit": "°C",
    });
    assert_eq!(hub.attributes(HEATING), expected);
    // It decides itself, and says nothing about the temperature in the room.
    node.says(&ClimateStateResponse {
        mode: 6,
        action: 4,
        current_temperature: f32::NAN,
        custom_fan_mode: "Whisper".into(),
        custom_preset: String::new(),
        preset: 2,
        ..warm()
    });
    hub.until_it_is(HEATING, "auto").await?;
    expected["hvac_action"] = json!("idle");
    expected["current_temperature"] = Value::Null;
    expected["fan_mode"] = json!("Whisper");
    expected["preset_mode"] = json!("away");
    assert_eq!(hub.attributes(HEATING), expected);
    // A heat pump in winter.
    node.says(&ClimateStateResponse {
        action: 7,
        ..warm()
    });
    hub.until_it_is(HEATING, "heat").await?;
    assert_eq!(hub.attributes(HEATING)["hvac_action"], json!("defrosting"));
    node.says(&ClimateStateResponse {
        missing_state: true,
        ..warm()
    });
    hub.until_it_is(HEATING, "unknown").await?;
    assert_eq!(hub.attributes(HEATING)["temperature"], Value::Null);
    hub.stop().await
}

/// It counts in Fahrenheit, and the home in Celsius. The expected numbers are
/// those of `display_temp` and `_celsius_to_fahrenheit` in Home Assistant.
#[tokio::test]
async fn heating_that_counts_in_other_degrees() -> TestResult {
    let scratch = Scratch::new()?;
    let heating = ListEntitiesClimateResponse {
        visual_min_temperature: 41.0,
        visual_max_temperature: 85.0,
        temperature_unit: 1,
        // Two temperatures are possible, and one.
        feature_flags: 1 | 2,
        ..heating()
    };
    let state = ClimateStateResponse {
        current_temperature: 68.9,
        target_temperature_low: 70.0,
        target_temperature_high: 80.6,
        ..warm()
    };
    let (hub, mut node) = started(&scratch, setup().with(&heating).being(&state)).await?;
    hub.until_it_is(HEATING, "heat").await?;
    let shown = hub.attributes(HEATING);
    for (name, expected) in [
        ("min_temp", json!(5.0)),
        ("max_temp", json!(29.4)),
        ("current_temperature", json!(20.5)),
        ("temperature", json!(21.1)),
        ("target_temp_low", json!(21.1)),
        ("target_temp_high", json!(27.0)),
        ("temperature_unit", json!("°C")),
    ] {
        assert_eq!(shown[name], expected, "{name}");
    }
    let set = "climate.set_temperature";
    let range = json!({ "target_temp_low": 21.5, "target_temp_high": 29.4 });
    for (data, low, high) in [
        (json!({ "temperature": 21.5 }), Some(70.7), None),
        (range, Some(70.7), Some(84.92)),
    ] {
        hub.call(set, HEATING, data).await?;
        let expected = ClimateCommandRequest {
            key: 1,
            has_target_temperature_low: low.is_some(),
            target_temperature_low: low.unwrap_or_default(),
            has_target_temperature_high: high.is_some(),
            target_temperature_high: high.unwrap_or_default(),
            ..Default::default()
        };
        assert_eq!(node.is_told::<ClimateCommandRequest>().await?, expected);
    }
    hub.stop().await
}

#[tokio::test]
async fn heating_is_set() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, mut node) = started(&scratch, setup().with(&heating()).being(&warm())).await?;
    hub.until_it_is(HEATING, "heat").await?;
    let empty = || ClimateCommandRequest {
        key: 1,
        ..Default::default()
    };
    let mode = |mode| ClimateCommandRequest {
        has_mode: true,
        mode,
        ..empty()
    };
    let set = "climate.set_temperature";
    for (service, data, expected) in [
        (
            "climate.set_hvac_mode",
            json!({ "hvac_mode": "auto" }),
            mode(6),
        ),
        ("climate.turn_off", json!({}), mode(0)),
        ("climate.toggle", json!({}), mode(0)),
        // Neither of its two other modes is the only one; it heats.
        ("climate.turn_on", json!({}), mode(3)),
        (
            set,
            json!({ "temperature": 22.5 }),
            ClimateCommandRequest {
                has_target_temperature: true,
                target_temperature: 22.5,
                ..empty()
            },
        ),
        (
            set,
            json!({ "temperature": "20", "hvac_mode": "heat" }),
            ClimateCommandRequest {
                has_target_temperature: true,
                target_temperature: 20.0,
                ..mode(3)
            },
        ),
    ] {
        hub.call(service, HEATING, data).await?;
        let told = node.is_told::<ClimateCommandRequest>().await?;
        assert_eq!(told, expected, "{service}");
    }
    hub.stop().await
}

#[tokio::test]
async fn heating_has_more_to_set_than_the_temperature() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, mut node) = started(&scratch, setup().with(&heating()).being(&warm())).await?;
    hub.until_it_is(HEATING, "heat").await?;
    let empty = || ClimateCommandRequest {
        key: 1,
        ..Default::default()
    };
    for (service, data, expected) in [
        (
            "climate.set_humidity",
            json!({ "humidity": 55 }),
            ClimateCommandRequest {
                has_target_humidity: true,
                target_humidity: 55.0,
                ..empty()
            },
        ),
        (
            "climate.set_fan_mode",
            json!({ "fan_mode": "low" }),
            ClimateCommandRequest {
                has_fan_mode: true,
                fan_mode: 3,
                ..empty()
            },
        ),
        (
            "climate.set_fan_mode",
            json!({ "fan_mode": "Whisper" }),
            ClimateCommandRequest {
                has_custom_fan_mode: true,
                custom_fan_mode: "Whisper".into(),
                ..empty()
            },
        ),
        (
            "climate.set_preset_mode",
            json!({ "preset_mode": "away" }),
            ClimateCommandRequest {
                has_preset: true,
                preset: 2,
                ..empty()
            },
        ),
        (
            "climate.set_preset_mode",
            json!({ "preset_mode": "Guests" }),
            ClimateCommandRequest {
                has_custom_preset: true,
                custom_preset: "Guests".into(),
                ..empty()
            },
        ),
        (
            "climate.set_swing_mode",
            json!({ "swing_mode": "off" }),
            ClimateCommandRequest {
                has_swing_mode: true,
                ..empty()
            },
        ),
    ] {
        hub.call(service, HEATING, data).await?;
        let told = node.is_told::<ClimateCommandRequest>().await?;
        assert_eq!(told, expected, "{service}");
    }
    let set = "climate.set_temperature";
    for (service, data, why) in [
        (
            set,
            json!({ "temperature": 31 }),
            "takes 5 to 30 for `temperature`",
        ),
        (set, json!({}), "needs a `temperature`"),
        (
            set,
            json!({ "target_temp_low": 18, "target_temp_high": 20 }),
            "cannot do that",
        ),
        (
            "climate.set_humidity",
            json!({ "humidity": 80 }),
            "takes 30 to 70 for `humidity`",
        ),
        (
            "climate.set_hvac_mode",
            json!({ "hvac_mode": "cool" }),
            "takes `off`, `heat`, `auto` for `hvac_mode`",
        ),
        (
            "climate.set_fan_mode",
            json!({ "fan_mode": "high" }),
            "takes `auto`, `low`, `Whisper` for `fan_mode`",
        ),
    ] {
        let refused = hub.refused(service, HEATING, data).await?;
        assert!(refused.contains(why), "{refused}");
    }
    assert_eq!(node.commands_left(), 0);
    hub.stop().await
}

/// One that heats below one temperature and cools above another. Its software
/// is from before the time when a device said in one number what it can.
#[tokio::test]
async fn heating_and_cooling_have_two_temperatures() -> TestResult {
    let scratch = Scratch::new()?;
    let mut setup = setup().with(&ListEntitiesClimateResponse {
        supported_modes: vec![1, 0, 2, 3],
        supports_current_temperature: true,
        supports_two_point_target_temperature: true,
        feature_flags: 0,
        visual_current_temperature_step: 0.0,
        supported_fan_modes: Vec::new(),
        supported_custom_fan_modes: Vec::new(),
        supported_swing_modes: Vec::new(),
        supported_presets: Vec::new(),
        supported_custom_presets: Vec::new(),
        ..heating()
    });
    setup.version = (1, 12);
    let state = ClimateStateResponse {
        mode: 1,
        target_temperature_low: 18.0,
        target_temperature_high: 24.0,
        ..warm()
    };
    let (hub, mut node) = started(&scratch, setup.being(&state)).await?;
    hub.until_it_is(HEATING, "heat_cool").await?;
    assert_eq!(
        hub.attributes(HEATING),
        json!({
            "hvac_modes": ["heat_cool", "off", "cool", "heat"],
            "min_temp": 5.0, "max_temp": 30.0, "target_temp_step": 0.5,
            "current_temperature": 19.0, "target_temp_low": 18.0, "target_temp_high": 24.0,
            "supported_features": 386, "temperature_unit": "°C",
        })
    );
    let range = json!({ "target_temp_low": 17, "target_temp_high": 23.5 });
    hub.call("climate.set_temperature", HEATING, range).await?;
    let expected = ClimateCommandRequest {
        key: 1,
        has_target_temperature_low: true,
        target_temperature_low: 17.0,
        has_target_temperature_high: true,
        target_temperature_high: 23.5,
        ..ClimateCommandRequest::default()
    };
    assert_eq!(node.is_told::<ClimateCommandRequest>().await?, expected);
    let wrong = json!({ "target_temp_low": 24, "target_temp_high": 20 });
    let refused = hub
        .refused("climate.set_temperature", HEATING, wrong)
        .await?;
    assert!(
        refused.contains("takes no `target_temp_low` that is higher"),
        "{refused}"
    );
    hub.call("climate.turn_on", HEATING, json!({})).await?;
    let told = node.is_told::<ClimateCommandRequest>().await?;
    assert!(told.has_mode && told.mode == 1, "{told:?}");
    // It decides itself when to do which, between the two.
    node.says(&ClimateStateResponse { mode: 6, ..state });
    hub.until_it_is(HEATING, "auto").await?;
    let attributes = hub.attributes(HEATING);
    assert_eq!(attributes["target_temp_low"], json!(18.0));
    assert_eq!(attributes["target_temp_high"], json!(24.0));
    hub.stop().await
}

const FAN: &str = "fan.garage_fan";

/// The device with a fan that is on.
fn with_a_fan() -> Setup {
    let fan = ListEntitiesFanResponse {
        key: 1,
        object_id: "fan".into(),
        name: "Fan".into(),
        supports_oscillation: true,
        supports_speed: true,
        supports_direction: true,
        supported_speed_count: 3,
        supported_preset_modes: vec!["Night".into()],
        ..ListEntitiesFanResponse::default()
    };
    let state = FanStateResponse {
        key: 1,
        state: true,
        oscillating: true,
        direction: 1,
        speed_level: 2,
        ..FanStateResponse::default()
    };
    setup().with(&fan).being(&state)
}

#[tokio::test]
async fn a_fan_shows_what_it_does() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, _node) = started(&scratch, with_a_fan()).await?;
    hub.until_it_is(FAN, "on").await?;
    assert_eq!(
        hub.attributes(FAN),
        json!({
            "direction": "reverse", "oscillating": true, "percentage": 66,
            "percentage_step": 100.0 / 3.0, "preset_mode": "", "preset_modes": ["Night"],
            "supported_features": 63,
        })
    );
    hub.stop().await
}

#[tokio::test]
async fn a_fan_is_set() -> TestResult {
    let scratch = Scratch::new()?;
    let (hub, mut node) = started(&scratch, with_a_fan()).await?;
    hub.until_it_is(FAN, "on").await?;
    let empty = || FanCommandRequest {
        key: 1,
        ..Default::default()
    };
    let on = || FanCommandRequest {
        has_state: true,
        state: true,
        ..empty()
    };
    let off = || FanCommandRequest {
        has_state: true,
        ..empty()
    };
    let speed = |speed_level| FanCommandRequest {
        has_speed_level: true,
        speed_level,
        ..on()
    };
    let night = |command| FanCommandRequest {
        has_preset_mode: true,
        preset_mode: "Night".into(),
        ..command
    };
    for (service, data, expected) in [
        ("fan.turn_on", json!({}), on()),
        ("fan.turn_on", json!({ "percentage": 34 }), speed(2)),
        (
            "fan.turn_on",
            json!({ "preset_mode": "Night" }),
            night(on()),
        ),
        ("fan.turn_off", json!({}), off()),
        ("fan.toggle", json!({}), off()),
        ("homeassistant.turn_off", json!({}), off()),
        ("fan.set_percentage", json!({ "percentage": 33 }), speed(1)),
        ("fan.set_percentage", json!({ "percentage": 100 }), speed(3)),
        ("fan.set_percentage", json!({ "percentage": 0 }), off()),
        ("fan.increase_speed", json!({}), speed(3)),
        (
            "fan.increase_speed",
            json!({ "percentage_step": 90 }),
            speed(3),
        ),
        ("fan.decrease_speed", json!({}), speed(1)),
        (
            "fan.decrease_speed",
            json!({ "percentage_step": 66 }),
            off(),
        ),
        (
            "fan.oscillate",
            json!({ "oscillating": "off" }),
            FanCommandRequest {
                has_oscillating: true,
                ..empty()
            },
        ),
        (
            "fan.set_direction",
            json!({ "direction": "reverse" }),
            FanCommandRequest {
                has_direction: true,
                direction: 1,
                ..empty()
            },
        ),
        (
            "fan.set_preset_mode",
            json!({ "preset_mode": "Night" }),
            night(empty()),
        ),
    ] {
        hub.call(service, FAN, data).await?;
        assert_eq!(
            node.is_told::<FanCommandRequest>().await?,
            expected,
            "{service}"
        );
    }
    let loud = json!({ "preset_mode": "Loud" });
    let refused = hub.refused("fan.set_preset_mode", FAN, loud).await?;
    assert!(
        refused.contains("takes `Night` for `preset_mode`"),
        "{refused}"
    );
    hub.stop().await
}

#[tokio::test]
async fn a_button_shows_when_it_was_pressed() -> TestResult {
    let scratch = Scratch::new()?;
    let id = "button.garage_restart";
    let restart = ListEntitiesButtonResponse {
        key: 1,
        object_id: "restart".into(),
        name: "Restart".into(),
        device_class: "restart".into(),
        ..ListEntitiesButtonResponse::default()
    };
    let (hub, mut node) = started(&scratch, setup().with(&restart)).await?;
    hub.until_it_is(id, "unknown").await?;
    assert_eq!(hub.attributes(id), json!({ "device_class": "restart" }));
    hub.call("button.press", id, json!({})).await?;
    let expected = ButtonCommandRequest {
        key: 1,
        device_id: 0,
    };
    assert_eq!(node.is_told::<ButtonCommandRequest>().await?, expected);
    let pressed = hub.state(id).ok_or("no state")?;
    assert!(
        pressed.starts_with("20") && pressed.ends_with("+00:00"),
        "{pressed}"
    );
    // It does what it says, and still knows when it was pressed.
    let (setup, address) = node.goes().await?;
    hub.until_it_is(id, "unavailable").await?;
    let node = setup.plug_in_at(address).await?;
    hub.until_it_is(id, &pressed).await?;
    // It is set up anew, and has another button with the same key.
    let (mut setup, address) = node.goes().await?;
    let bell = ListEntitiesButtonResponse {
        object_id: "bell".into(),
        name: "Bell".into(),
        ..restart
    };
    setup.things = vec![bell.body()];
    let _node = setup.plug_in_at(address).await?;
    hub.until_it_is("button.garage_bell", "unknown").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_number_and_a_selection() -> TestResult {
    let scratch = Scratch::new()?;
    let (delay, mode) = ("number.garage_delay", "select.garage_mode");
    let number = ListEntitiesNumberResponse {
        key: 1,
        object_id: "delay".into(),
        name: "Delay".into(),
        min_value: 1.0,
        max_value: 60.0,
        step: 0.1,
        unit_of_measurement: "s".into(),
        mode: 2,
        device_class: "duration".into(),
        ..ListEntitiesNumberResponse::default()
    };
    let select = ListEntitiesSelectResponse {
        key: 2,
        object_id: "mode".into(),
        name: "Mode".into(),
        options: vec!["Calm".into(), "Party".into(), "Away".into()],
        ..ListEntitiesSelectResponse::default()
    };
    let chosen = |state: &str| SelectStateResponse {
        key: 2,
        state: state.into(),
        ..SelectStateResponse::default()
    };
    let setup = setup()
        .with(&number)
        .with(&select)
        .being(&NumberStateResponse {
            key: 1,
            state: 2.3,
            ..Default::default()
        });
    let (hub, mut node) = started(&scratch, setup).await?;
    hub.until_it_is(delay, "2.3").await?;
    assert_eq!(
        hub.attributes(delay),
        json!({
            "device_class": "duration", "max": 60.0, "min": 1.0, "mode": "slider", "step": 0.1,
            "unit_of_measurement": "s",
        })
    );
    hub.call("number.set_value", delay, json!({ "value": 12.5 }))
        .await?;
    let expected = NumberCommandRequest {
        key: 1,
        state: 12.5,
        device_id: 0,
    };
    assert_eq!(node.is_told::<NumberCommandRequest>().await?, expected);
    let refused = hub
        .refused("number.set_value", delay, json!({ "value": 0.5 }))
        .await?;
    assert!(refused.contains("takes 1 to 60 for `value`"), "{refused}");

    assert_eq!(hub.state(mode).as_deref(), Some("unknown"));
    let expected = json!({ "options": ["Calm", "Party", "Away"] });
    assert_eq!(hub.attributes(mode), expected);
    let next = |cycle: bool| json!({ "cycle": cycle });
    for (now, service, data, expected) in [
        ("", "select_next", json!({}), "Calm"),
        ("", "select_previous", json!({}), "Away"),
        ("Calm", "select_next", json!({}), "Party"),
        ("Away", "select_next", json!({}), "Calm"),
        ("Away", "select_next", next(false), "Away"),
        ("Calm", "select_previous", json!({}), "Away"),
        ("Calm", "select_previous", next(false), "Calm"),
        ("Away", "select_previous", next(false), "Party"),
        ("Party", "select_first", json!({}), "Calm"),
        ("Party", "select_last", json!({}), "Away"),
        (
            "Party",
            "select_option",
            json!({ "option": "Calm" }),
            "Calm",
        ),
    ] {
        if !now.is_empty() {
            node.says(&chosen(now));
            hub.until_it_is(mode, now).await?;
        }
        hub.call(&format!("select.{service}"), mode, data).await?;
        let told = node.is_told::<SelectCommandRequest>().await?;
        assert_eq!((told.key, &*told.state), (2, expected), "{now} {service}");
    }
    let loud = json!({ "option": "Loud" });
    let refused = hub.refused("select.select_option", mode, loud).await?;
    assert!(
        refused.contains("takes `Calm`, `Party`, `Away` for `option`"),
        "{refused}"
    );
    // Something that is not on the list.
    node.says(&chosen("Loud"));
    hub.until_it_is(mode, "unknown").await?;
    hub.stop().await
}

/// Everybody in the house wants the same: those who can do it.
#[tokio::test]
async fn all_of_a_kind_can_be_asked_at_once() -> TestResult {
    let scratch = Scratch::new()?;
    let window = ListEntitiesCoverResponse {
        key: 2,
        object_id: "window".into(),
        name: "Window".into(),
        supports_stop: false,
        ..door()
    };
    let lock = |key, name: &str, supports_open| ListEntitiesLockResponse {
        key,
        object_id: name.into(),
        name: name.into(),
        supports_open,
        ..ListEntitiesLockResponse::default()
    };
    let setup = setup().with(&door()).with(&window);
    let setup = setup.with(&lock(3, "gate", true));
    let setup = setup.with(&lock(4, "vault", false));
    let (hub, mut node) = started(&scratch, setup).await?;
    hub.call("cover.close_cover", "all", json!({})).await?;
    let mut keys = Vec::new();
    for _ in 0..2 {
        keys.push(node.is_told::<CoverCommandRequest>().await?.key);
    }
    hub.call("lock.lock", "all", json!({})).await?;
    for _ in 0..2 {
        keys.push(node.is_told::<LockCommandRequest>().await?.key);
    }
    keys.sort_unstable();
    assert_eq!(keys, [1, 2, 3, 4]);
    hub.call("cover.stop_cover", "all", json!({})).await?;
    assert!(node.is_told::<CoverCommandRequest>().await?.stop);
    hub.call("lock.open", "all", json!({})).await?;
    assert_eq!(node.is_told::<LockCommandRequest>().await?.key, 3);
    assert_eq!(node.commands_left(), 0);
    hub.stop().await
}

/// One of two doors is not there. The other one is asked all the same.
#[tokio::test]
async fn a_door_that_is_not_there_is_left_out() -> TestResult {
    let scratch = Scratch::new()?;
    let lock = ListEntitiesLockResponse {
        key: 1,
        ..ListEntitiesLockResponse::default()
    };
    let gate = Setup::new("gate", "Gate", "00:00:5E:00:53:2B").with(&lock);
    let gate = gate.plug_in().await?;
    let mut garage = setup().with(&lock).plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&gate), at(&garage)])?;
    hub.until_it_is("lock.garage", "unknown").await?;
    hub.until_it_is("lock.gate", "unknown").await?;
    garage.is_heard().await?;
    gate.unplug().await?;
    hub.until_it_is("lock.gate", "unavailable").await?;
    for both in ["lock.gate, lock.garage", "all"] {
        hub.call("lock.lock", both, json!({})).await?;
        garage.is_told::<LockCommandRequest>().await?;
    }
    assert_eq!(garage.commands_left(), 0);
    hub.stop().await
}
