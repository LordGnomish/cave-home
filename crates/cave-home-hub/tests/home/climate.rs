// SPDX-License-Identifier: Apache-2.0
//! The services of `climate` (`components/climate/__init__.py` of Home
//! Assistant 2026.5.2).

use crate::support::{OneDevice, TestResult, add, attributes, call, entity, notes, room};
use cave_home_hub::command::{Climate, Command, HvacMode, Percent, Temperature};
use cave_home_hub::feature::climate::{
    FAN_MODE, PRESET_MODE, SWING_HORIZONTAL_MODE, SWING_MODE, TARGET_HUMIDITY, TARGET_TEMPERATURE,
    TARGET_TEMPERATURE_RANGE, TURN_OFF, TURN_ON,
};
use serde_json::{Value, json};

const fn to(to: f64, mode: Option<HvacMode>) -> Climate {
    let to = Temperature::To(to);
    Climate::Temperature { to, mode }
}

const fn between(low: f64, high: f64) -> Climate {
    Climate::Temperature {
        to: Temperature::Between(low, high),
        mode: None,
    }
}

/// An air conditioner that can do everything there is.
fn everything() -> Value {
    let can = TARGET_TEMPERATURE | TARGET_TEMPERATURE_RANGE | TARGET_HUMIDITY | FAN_MODE;
    let can = can | PRESET_MODE | SWING_MODE | SWING_HORIZONTAL_MODE | TURN_OFF | TURN_ON;
    json!({
        "supported_features": can,
        "hvac_modes": ["off", "heat", "cool", "heat_cool"],
        "min_temp": 16, "max_temp": 30.5, "min_humidity": 40, "max_humidity": 60,
        "fan_modes": ["low", "high"], "preset_modes": ["away", "sleep"],
        "swing_modes": ["on", "off"], "swing_horizontal_modes": ["left", "right"],
    })
}

#[tokio::test]
async fn an_air_conditioner_is_set() -> TestResult {
    let mut cooler = OneDevice::new("climate")?;
    cooler.says("cool", &everything())?;
    let half = Percent::new(50).ok_or("half is a part")?;
    for (service, data, expected) in [
        (
            "set_temperature",
            json!({ "temperature": 21.5 }),
            to(21.5, None),
        ),
        (
            "set_temperature",
            json!({ "temperature": "16" }),
            to(16.0, None),
        ),
        (
            "set_temperature",
            json!({ "temperature": 30.5, "hvac_mode": "heat" }),
            to(30.5, Some(HvacMode::Heat)),
        ),
        // It is the device that has to know what it does with this mode.
        (
            "set_temperature",
            json!({ "temperature": 20, "hvac_mode": "dry" }),
            to(20.0, Some(HvacMode::Dry)),
        ),
        (
            "set_temperature",
            json!({ "target_temp_low": 18, "target_temp_high": 23.5 }),
            between(18.0, 23.5),
        ),
        (
            "set_temperature",
            json!({ "target_temp_low": 20, "target_temp_high": 20 }),
            between(20.0, 20.0),
        ),
        (
            "set_hvac_mode",
            json!({ "hvac_mode": "heat_cool" }),
            Climate::Mode(HvacMode::HeatCool),
        ),
        (
            "set_hvac_mode",
            json!({ "hvac_mode": "off" }),
            Climate::Mode(HvacMode::Off),
        ),
        (
            "set_humidity",
            json!({ "humidity": 50.9 }),
            Climate::Humidity(half),
        ),
        (
            "set_preset_mode",
            json!({ "preset_mode": "sleep" }),
            Climate::Preset("sleep".to_owned()),
        ),
        (
            "set_fan_mode",
            json!({ "fan_mode": "high" }),
            Climate::FanMode("high".to_owned()),
        ),
        (
            "set_swing_mode",
            json!({ "swing_mode": "off" }),
            Climate::SwingMode("off".to_owned()),
        ),
        (
            "set_swing_horizontal_mode",
            json!({ "swing_horizontal_mode": "left" }),
            Climate::SwingHorizontalMode("left".to_owned()),
        ),
        ("turn_off", json!({}), Climate::Off),
        ("turn_on", json!({}), Climate::On(Some(HvacMode::HeatCool))),
    ] {
        let command = cooler.asks(service, &data).await?;
        assert_eq!(command, Command::Climate(expected), "{service} {data}");
    }
    // The state is still what the device has said.
    assert!(cooler.home.states().is_state(&cooler.id, "cool"));
    Ok(())
}

#[tokio::test]
async fn a_temperature_beyond_the_limits_or_without_a_meaning_is_refused() -> TestResult {
    let cooler = OneDevice::new("climate")?;
    cooler.says("cool", &everything())?;
    for (service, data, why) in [
        (
            "set_temperature",
            json!({ "temperature": 15.9 }),
            "takes 16 to 30.5 for `temperature`",
        ),
        (
            "set_temperature",
            json!({ "temperature": 31 }),
            "takes 16 to 30.5 for `temperature`",
        ),
        (
            "set_temperature",
            json!({ "target_temp_low": 15, "target_temp_high": 20 }),
            "takes 16 to 30.5 for `target_temp_low`",
        ),
        (
            "set_temperature",
            json!({ "target_temp_low": 20, "target_temp_high": 40 }),
            "takes 16 to 30.5 for `target_temp_high`",
        ),
        (
            "set_temperature",
            json!({ "target_temp_low": 21, "target_temp_high": 20 }),
            "`target_temp_low` that is higher than `target_temp_high`",
        ),
        (
            "set_temperature",
            json!({ "target_temp_low": 21 }),
            "needs a `target_temp_high`",
        ),
        (
            "set_temperature",
            json!({ "target_temp_high": 21 }),
            "needs a `target_temp_low`",
        ),
        (
            "set_temperature",
            json!({ "temperature": 20, "target_temp_low": 20, "target_temp_high": 21 }),
            "either `temperature` or `target_temp_low`",
        ),
        (
            "set_temperature",
            json!({ "hvac_mode": "heat" }),
            "needs a `temperature`",
        ),
        (
            "set_temperature",
            json!({ "temperature": "warm" }),
            "a number for `temperature`",
        ),
        (
            "set_temperature",
            json!({ "temperature": 20, "hvac_mode": "warm" }),
            "`off`, `heat`, `cool`, `heat_cool`, `auto`, `dry`, `fan_only` for `hvac_mode`",
        ),
    ] {
        let said = cooler.refuses(service, &data).await?;
        assert!(said.contains(why), "{service} {data}: {said}");
    }
    Ok(())
}

#[tokio::test]
async fn a_mode_that_an_air_conditioner_does_not_have_is_refused() -> TestResult {
    let cooler = OneDevice::new("climate")?;
    cooler.says("cool", &everything())?;
    for (service, data, why) in [
        (
            "set_hvac_mode",
            json!({ "hvac_mode": "dry" }),
            "`off`, `heat`, `cool`, `heat_cool` for `hvac_mode`",
        ),
        (
            "set_hvac_mode",
            json!({ "hvac_mode": "warm" }),
            "`fan_only` for `hvac_mode`",
        ),
        ("set_hvac_mode", json!({}), "needs a `hvac_mode`"),
        (
            "set_humidity",
            json!({ "humidity": 39 }),
            "takes 40 to 60 for `humidity`",
        ),
        (
            "set_humidity",
            json!({ "humidity": 61 }),
            "takes 40 to 60 for `humidity`",
        ),
        (
            "set_preset_mode",
            json!({ "preset_mode": "Sleep" }),
            "`away`, `sleep` for `preset_mode`",
        ),
        (
            "set_fan_mode",
            json!({ "fan_mode": "turbo" }),
            "`low`, `high` for `fan_mode`",
        ),
        (
            "set_swing_mode",
            json!({ "swing_mode": "left" }),
            "`on`, `off` for `swing_mode`",
        ),
        (
            "set_swing_horizontal_mode",
            json!({ "swing_horizontal_mode": "on" }),
            "`left`, `right` for `swing_horizontal_mode`",
        ),
        (
            "turn_on",
            json!({ "hvac_mode": "heat" }),
            "does not take `hvac_mode`",
        ),
    ] {
        let said = cooler.refuses(service, &data).await?;
        assert!(said.contains(why), "{service} {data}: {said}");
    }
    Ok(())
}

/// A thermostat has said that it knows one temperature and nothing else.
#[tokio::test]
async fn a_service_is_for_what_the_device_has_said_it_can_do() -> TestResult {
    let can = |features: u32| json!({ "supported_features": features });
    let mut heater = OneDevice::new("climate")?;
    let cannot = "the device cannot do that";
    let services = [
        (
            "set_temperature",
            json!({ "temperature": 20 }),
            TARGET_TEMPERATURE,
        ),
        (
            "set_temperature",
            json!({ "target_temp_low": 20, "target_temp_high": 21 }),
            TARGET_TEMPERATURE_RANGE,
        ),
        ("set_humidity", json!({ "humidity": 50 }), TARGET_HUMIDITY),
        ("set_fan_mode", json!({ "fan_mode": "a" }), FAN_MODE),
        (
            "set_preset_mode",
            json!({ "preset_mode": "a" }),
            PRESET_MODE,
        ),
        ("set_swing_mode", json!({ "swing_mode": "a" }), SWING_MODE),
        (
            "set_swing_horizontal_mode",
            json!({ "swing_horizontal_mode": "a" }),
            SWING_HORIZONTAL_MODE,
        ),
        ("turn_on", json!({}), TURN_ON),
        ("turn_off", json!({}), TURN_OFF),
    ];
    for (service, data, needs) in &services {
        for all_but_it in [can(1023 & !needs), can(0), json!({})] {
            heater.says("heat", &all_but_it)?;
            let said = heater.refuses(service, data).await?;
            assert!(said.contains(cannot), "{service} {data}: {said}");
        }
        let mut looks = can(*needs);
        for list in [
            "fan_modes",
            "preset_modes",
            "swing_modes",
            "swing_horizontal_modes",
        ] {
            looks[list] = json!(["a"]);
        }
        heater.says("heat", &looks)?;
        heater.asks(service, data).await?;
    }
    // Whoever has said nothing of modes has none.
    heater.says("heat", &can(FAN_MODE))?;
    let said = heater
        .refuses("set_fan_mode", &json!({ "fan_mode": "a" }))
        .await?;
    assert!(said.contains("the device has no `fan_modes`"), "{said}");
    heater
        .refuses("set_hvac_mode", &json!({ "hvac_mode": "heat" }))
        .await?;
    Ok(())
}

/// One of two has no temperature to set, or no single one. That is an error
/// before anybody is asked, and the other one is not either.
#[tokio::test]
async fn nobody_is_asked_if_one_that_is_named_cannot_do_it() -> TestResult {
    let mut heater = OneDevice::new("climate")?;
    heater.says("heat", &json!({ "supported_features": TARGET_TEMPERATURE }))?;
    let (control, mut others) = notes();
    let air = heater
        .home
        .add_entity(entity("climate", "2", "Air"), control)?;
    for can in [FAN_MODE, TARGET_TEMPERATURE_RANGE] {
        let looks = attributes([("supported_features", json!(can))]);
        heater.home.report(&air, "fan_only", looks)?;
        let data = json!({ "entity_id": [heater.id, air], "temperature": 20 });
        let answer = call(&heater.home, "climate.set_temperature", data).await;
        let error = answer.err().ok_or("it was not refused")?;
        assert_eq!(error.to_string(), "climate.air: the device cannot do that");
        assert!(heater.asked.try_recv().is_err(), "{can}");
        assert!(others.try_recv().is_err(), "{can}");
    }
    Ok(())
}

/// In the living room are a heater and an air conditioner that keeps between
/// two temperatures, from 18 on. Whoever wants 16 there for the night means the
/// heater.
#[tokio::test]
async fn what_takes_no_single_temperature_is_left_out_of_a_room() -> TestResult {
    let (_scratch, home) = room("living_room")?;
    let looks = json!({ "supported_features": TARGET_TEMPERATURE, "min_temp": 5, "max_temp": 30 });
    let (heater, mut asked) = add(&home, "climate.heater", "heat", &looks)?;
    let looks =
        json!({ "supported_features": TARGET_TEMPERATURE_RANGE, "min_temp": 18, "max_temp": 30 });
    let (cooler, mut other) = add(&home, "climate.cooler", "heat_cool", &looks)?;
    for degrees in [21.0, 16.0] {
        let data = json!({ "area_id": "living_room", "temperature": degrees });
        call(&home, "climate.set_temperature", data).await?;
        assert_eq!(asked.try_recv()?, Command::Climate(to(degrees, None)));
        assert!(other.try_recv().is_err());
        // By its name it is an error, and not one about the degrees.
        let data = json!({ "entity_id": cooler, "temperature": degrees });
        let answer = call(&home, "climate.set_temperature", data).await;
        let said = answer.err().map(|error| error.to_string());
        let cannot = "climate.cooler: the device cannot do that";
        assert_eq!(said.as_deref(), Some(cannot), "{degrees}");
    }
    // The other way round.
    let data = json!({ "area_id": "living_room", "target_temp_low": 19, "target_temp_high": 29 });
    call(&home, "climate.set_temperature", data).await?;
    assert_eq!(other.try_recv()?, Command::Climate(between(19.0, 29.0)));
    assert!(asked.try_recv().is_err());
    // One that takes a temperature, and not this one, is meant as well.
    let data = json!({ "area_id": "living_room", "temperature": 31 });
    let answer = call(&home, "climate.set_temperature", data).await;
    let said = answer.err().map(|error| error.to_string());
    let beyond = format!("{heater}: the device takes 5 to 30 for `temperature`");
    assert_eq!(said, Some(beyond));
    Ok(())
}

/// A heater that has never said which modes it has does not have this one.
#[tokio::test]
async fn what_has_no_modes_is_left_out_of_a_room() -> TestResult {
    let (_scratch, home) = room("bedroom")?;
    let looks = json!({ "hvac_modes": ["off", "cool"] });
    let (_, mut asked) = add(&home, "climate.cooler", "off", &looks)?;
    let looks = json!({ "supported_features": TARGET_TEMPERATURE });
    let (heater, mut other) = add(&home, "climate.heater", "heat", &looks)?;
    let cool = json!({ "area_id": "bedroom", "hvac_mode": "cool" });
    call(&home, "climate.set_hvac_mode", cool).await?;
    let expected = Command::Climate(Climate::Mode(HvacMode::Cool));
    assert_eq!(asked.try_recv()?, expected);
    assert!(other.try_recv().is_err());
    let cool = json!({ "entity_id": heater, "hvac_mode": "cool" });
    let answer = call(&home, "climate.set_hvac_mode", cool).await;
    assert!(answer.is_err(), "{answer:?}");
    Ok(())
}

#[tokio::test]
async fn a_device_without_limits_has_the_usual_ones() -> TestResult {
    let mut heater = OneDevice::new("climate")?;
    let can = TARGET_TEMPERATURE | TARGET_HUMIDITY;
    heater.says("heat", &json!({ "supported_features": can }))?;
    let warm = |degrees: f64| json!({ "temperature": degrees });
    let humid = |percent: u8| json!({ "humidity": percent });
    for data in [warm(7.0), warm(35.0)] {
        heater.asks("set_temperature", &data).await?;
    }
    for data in [warm(6.9), warm(35.1)] {
        let said = heater.refuses("set_temperature", &data).await?;
        assert!(said.contains("takes 7 to 35"), "{said}");
    }
    for data in [humid(30), humid(99)] {
        heater.asks("set_humidity", &data).await?;
    }
    for data in [humid(29), humid(100)] {
        let said = heater.refuses("set_humidity", &data).await?;
        assert!(said.contains("takes 30 to 99"), "{said}");
    }
    Ok(())
}

/// Which mode a device takes up when it goes on: the only one it has, or the
/// first one of three (`ClimateEntity.async_turn_on`).
#[tokio::test]
async fn a_device_goes_on_in_a_mode_it_has() -> TestResult {
    let mut heater = OneDevice::new("climate")?;
    let looks =
        |modes: Value| json!({ "supported_features": TURN_ON | TURN_OFF, "hvac_modes": modes });
    for (modes, expected) in [
        (json!(["off", "dry"]), Some(HvacMode::Dry)),
        (json!(["cool", "off"]), Some(HvacMode::Cool)),
        (json!(["fan_only", "off"]), Some(HvacMode::FanOnly)),
        (
            json!(["off", "cool", "heat", "heat_cool"]),
            Some(HvacMode::HeatCool),
        ),
        (json!(["off", "cool", "heat"]), Some(HvacMode::Heat)),
        (json!(["off", "auto", "cool"]), Some(HvacMode::Cool)),
        (json!(["off", "auto", "dry"]), None),
        (json!(["heat", "auto"]), Some(HvacMode::Heat)),
        (json!(["off"]), None),
        (json!(null), None),
    ] {
        heater.says("off", &looks(modes.clone()))?;
        for service in ["turn_on", "toggle"] {
            let command = heater.asks(service, &json!({})).await?;
            let expected = Command::Climate(Climate::On(expected));
            assert_eq!(command, expected, "{service} {modes}");
        }
        for state in ["dry", "unknown"] {
            heater.says(state, &looks(modes.clone()))?;
            let command = heater.asks("toggle", &json!({})).await?;
            assert_eq!(command, Command::Climate(Climate::Off), "{state}");
        }
    }
    // One of the two is enough, as in Home Assistant.
    for can in [TURN_ON, TURN_OFF] {
        heater.says("off", &json!({ "supported_features": can }))?;
        heater.asks("toggle", &json!({})).await?;
    }
    heater.says(
        "off",
        &json!({ "supported_features": 1023 & !(TURN_ON | TURN_OFF) }),
    )?;
    heater.refuses("toggle", &json!({})).await?;
    Ok(())
}
