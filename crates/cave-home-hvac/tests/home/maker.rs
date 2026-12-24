// SPDX-License-Identifier: Apache-2.0
//! A heat pump by way of its maker.

use crate::log::{Log, own};
use crate::portal::{Model, Mood, Portal, winter};
use crate::support::{Changes, Hub, TestError, TestResult, quick, within};
use cave_home_hvac::home::{
    HeatPumpConfig, HeatPumps, MakerPace, NoMaker, NotStarted, Pace, SignIn, SignInError, SignedIn,
};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

const HEATING: &str = "climate.e3_vitocal_250a_heating";
const HOT_WATER: &str = "number.e3_vitocal_250a_hot_water_target_temperature";
const EXTRA: &str = "switch.e3_vitocal_250a_extra_heat";
const TOKENS: &str = "heat-pump-sign-in.json";

fn pace() -> Pace {
    Pace {
        maker: MakerPace {
            every: Some(Duration::from_millis(40)),
            after_a_change: Duration::from_millis(5),
            signed_in_yet: Duration::from_millis(20),
            who_is_there: Duration::from_millis(100),
            ..MakerPace::default()
        },
        ..quick()
    }
}

fn config(hub: &Hub, portal: &Portal) -> HeatPumpConfig {
    HeatPumpConfig {
        maker: Some(portal.settings()),
        pace: pace(),
        ..HeatPumpConfig::new(hub.scratch.path())
    }
}

/// Somebody signs in.
async fn sign_in(hub: &Hub, portal: &Portal) -> TestResult {
    let sign_in = SignIn::begin(&portal.settings(), hub.scratch.path())?;
    let address = portal.sign_in(sign_in.address())?;
    Ok(sign_in.finish(&address).await?)
}

async fn signed_in() -> Result<(Hub, Portal), TestError> {
    signed_in_to(winter()).await
}

/// The same, with this heat pump.
pub async fn signed_in_to(model: Model) -> Result<(Hub, Portal), TestError> {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(model).await?;
    // The calls in here are quicker than those of a house.
    let mut config = config(&hub, &portal);
    if let Some(maker) = &mut config.maker {
        maker.calls_in_ten_minutes = 100_000;
        maker.calls_in_a_day = 100_000;
    }
    sign_in(&hub, &portal).await?;
    hub.start(config).await?;
    Ok((hub, portal))
}

#[tokio::test]
async fn the_home_shows_what_the_maker_says() -> TestResult {
    let (hub, _portal) = signed_in().await?;
    for (entity, state) in [
        ("sensor.e3_vitocal_250a_outside_temperature", "-2.4"),
        ("sensor.e3_vitocal_250a_supply_temperature", "33"),
        ("sensor.e3_vitocal_250a_return_temperature", "28.1"),
        ("sensor.e3_vitocal_250a_hot_water_temperature", "48.3"),
        ("binary_sensor.e3_vitocal_250a_compressor", "on"),
        ("sensor.e3_vitocal_250a_compressor_starts", "2210"),
        ("sensor.e3_vitocal_250a_compressor_hours", "8123"),
        // The maker says kilowatts for the one and watts for the other.
        ("sensor.e3_vitocal_250a_electricity_use", "1200"),
        ("sensor.e3_vitocal_250a_heat_output", "4600"),
        (
            "sensor.e3_vitocal_250a_heat_from_each_unit_of_electricity_today",
            "3.75",
        ),
        (
            "sensor.e3_vitocal_250a_heat_from_each_unit_of_electricity_this_year",
            "3.9",
        ),
        ("binary_sensor.e3_vitocal_250a_defrosting", "off"),
        ("binary_sensor.e3_vitocal_250a_fault", "off"),
        ("sensor.e3_vitocal_250a_quieter_now", "slightly"),
        ("button.e3_vitocal_250a_hot_water_now", "unknown"),
        (HOT_WATER, "50"),
        (HEATING, "auto"),
    ] {
        hub.until_it_is(entity, state).await?;
    }
    let looks = hub.attributes(HEATING);
    assert_eq!(looks["current_temperature"], json!(20.4));
    assert_eq!(looks["temperature"], json!(21.0));
    assert_eq!(
        (&looks["min_temp"], &looks["max_temp"]),
        (&json!(3.0), &json!(37.0))
    );
    assert_eq!(looks["hvac_modes"], json!(["off", "auto"]));
    assert_eq!(
        looks["preset_modes"],
        json!(["comfort", "eco", "home", "sleep"])
    );
    assert_eq!(looks["preset_mode"], "home");
    assert_eq!(looks["hvac_action"], "heating");
    assert_eq!(looks["heating_curve_shift"], json!(-1.0));
    let devices = hub.home.devices().list();
    assert_eq!(devices.len(), 1);
    hub.stop().await
}

#[tokio::test]
async fn what_the_home_wants_goes_to_the_maker() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HEATING, "auto").await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    let program = |name: &str| format!("heating.circuits.0.operating.programs.{name}");
    let mode = "heating.circuits.0.operating.modes.active/setMode".to_owned();
    let main = "heating.dhw.temperature.main/setTargetTemperature".to_owned();
    let once = "heating.dhw.oneTimeCharge";
    let comfort = program("comfort");
    for (service, entity, data, commands, shows) in [
        (
            "number.set_value",
            HOT_WATER,
            json!({ "value": 52 }),
            vec![(main, json!({ "temperature": 52 }))],
            (HOT_WATER, "state", json!("52")),
        ),
        (
            "climate.set_temperature",
            HEATING,
            json!({ "temperature": 22 }),
            vec![(
                format!("{}/setTemperature", program("normal")),
                json!({ "targetTemperature": 22.0 }),
            )],
            (HEATING, "temperature", json!(22.0)),
        ),
        (
            "climate.set_preset_mode",
            HEATING,
            json!({ "preset_mode": "comfort" }),
            vec![(format!("{comfort}/activate"), json!({}))],
            (HEATING, "temperature", json!(24.0)),
        ),
        (
            "climate.set_preset_mode",
            HEATING,
            json!({ "preset_mode": "eco" }),
            vec![
                (format!("{comfort}/deactivate"), json!({})),
                (format!("{}/activate", program("eco")), json!({})),
            ],
            (HEATING, "preset_mode", json!("eco")),
        ),
        (
            "climate.set_preset_mode",
            HEATING,
            json!({ "preset_mode": "home" }),
            vec![(format!("{}/deactivate", program("eco")), json!({}))],
            (HEATING, "preset_mode", json!("home")),
        ),
        (
            "climate.turn_off",
            HEATING,
            json!({}),
            vec![(mode, json!({ "mode": "standby" }))],
            (HEATING, "state", json!("off")),
        ),
        (
            "button.press",
            "button.e3_vitocal_250a_hot_water_now",
            json!({}),
            vec![(format!("{once}/activate"), json!({}))],
            (
                "binary_sensor.e3_vitocal_250a_hot_water_once",
                "state",
                json!("on"),
            ),
        ),
    ] {
        portal.with(|model| model.commands.clear());
        hub.call(service, entity, data).await?;
        assert_eq!(portal.commands(), commands, "{service}");
        let (entity, name, value) = shows;
        if name == "state" {
            hub.until_it_is(entity, value.as_str().unwrap_or_default())
                .await?;
        } else {
            hub.until_it_has(entity, name, value).await?;
        }
    }
    // Night comes by itself, and nobody can switch it on.
    let why = hub
        .refused(
            "climate.set_preset_mode",
            HEATING,
            json!({ "preset_mode": "sleep" }),
        )
        .await?;
    assert!(why.contains("by the times"), "{why}");
    hub.stop().await
}

/// It takes a temperature and nothing else, as in Home Assistant.
#[tokio::test]
async fn the_hot_water_takes_a_temperature() -> TestResult {
    let (hub, portal) = signed_in().await?;
    let water = "water_heater.e3_vitocal_250a_hot_water";
    hub.until_it_is(water, "on").await?;
    let warmer = json!({ "temperature": 52 });
    hub.call("water_heater.set_temperature", water, warmer)
        .await?;
    let main = "heating.dhw.temperature.main/setTargetTemperature".to_owned();
    let expected = [(main, json!({ "temperature": 52 }))];
    assert_eq!(portal.commands(), expected);
    hub.until_it_has(water, "temperature", json!(52.0)).await?;
    // The number for the same is still there.
    hub.until_it_is(HOT_WATER, "52").await?;
    for (service, data) in [
        // More than the heat pump takes.
        ("water_heater.set_temperature", json!({ "temperature": 61 })),
        // A call that is only done by half would say that it is done.
        (
            "water_heater.set_temperature",
            json!({ "temperature": 50, "operation_mode": "off" }),
        ),
        (
            "water_heater.set_operation_mode",
            json!({ "operation_mode": "off" }),
        ),
        ("water_heater.turn_off", json!({})),
    ] {
        hub.refused(service, water, data).await?;
    }
    assert_eq!(portal.commands(), expected);
    hub.stop().await
}

/// What the maker says of the hot water itself counts, and else how the heating
/// runs.
#[tokio::test]
async fn whether_there_is_hot_water() -> TestResult {
    let (hub, portal) = signed_in().await?;
    let water = "water_heater.e3_vitocal_250a_hot_water";
    let modes = "heating.circuits.0.operating.modes.active";
    for (mode, state) in [
        ("standby", "off"),
        ("dhw", "on"),
        ("heating", "off"),
        ("forcedNormal", "on"),
        ("something new", "unknown"),
        ("forcedReduced", "off"),
        ("dhwAndHeatingCooling", "on"),
    ] {
        portal.with(|model| model.set(modes, "value", json!(mode)));
        hub.until_it_is(water, state).await?;
    }
    for word in ["off", "on"] {
        portal.with(|model| {
            let known = |one: &Value| one["feature"] == "heating.dhw";
            model.features.retain(|one| !known(one));
            model.features.push(json!({
                "feature": "heating.dhw", "isEnabled": true, "isReady": true, "commands": {},
                "properties": { "status": { "type": "string", "value": word } },
            }));
            model.set(modes, "value", json!("heating"));
        });
        hub.until_it_is(water, word).await?;
    }
    // Without a tank it has no hot water.
    portal.with(|model| {
        let is_of_the_water = |one: &Value| {
            let name = one["feature"].as_str().unwrap_or_default();
            name.starts_with("heating.dhw")
        };
        model.features.retain(|one| !is_of_the_water(one));
    });
    hub.until_it_is(water, "unavailable").await?;
    hub.stop().await
}

/// The maker takes a command and says something old for a moment. Whoever turns
/// it back at once means that.
#[tokio::test]
async fn a_command_counts_before_the_maker_says_so() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| model.is_prompt = false);
    hub.call("number.set_value", HOT_WATER, json!({ "value": 55 }))
        .await?;
    // The state is still what the heat pump says.
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("50"));
    hub.call("number.set_value", HOT_WATER, json!({ "value": 50 }))
        .await?;
    let told: Vec<Value> = portal
        .commands()
        .into_iter()
        .map(|(_, body)| body["temperature"].clone())
        .collect();
    assert_eq!(told, [json!(55), json!(50)]);
    hub.stop().await
}

#[tokio::test]
async fn a_command_that_is_not_taken_is_an_error() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    let failed = json!({ "data": { "success": false, "reason": "COMMAND_EXECUTION_FAILED" } });
    let away = json!({ "statusCode": 400, "errorType": "DEVICE_COMMUNICATION_ERROR" });
    for (mood, says) in [
        (Mood::Says(200, failed.to_string()), "has not done it"),
        (Mood::Says(400, "{}".to_owned()), "has not done it"),
        (Mood::Says(400, away.to_string()), "does not answer"),
        (Mood::Says(502, "<html>".to_owned()), "cannot be reached"),
    ] {
        portal.with(|model| model.command_mood = mood);
        let why = hub
            .refused("number.set_value", HOT_WATER, json!({ "value": 55 }))
            .await?;
        assert!(why.contains(says), "{why}");
        assert_eq!(hub.state(HOT_WATER).as_deref(), Some("50"));
    }
    portal.with(|model| model.command_mood = Mood::Willing);
    hub.call("number.set_value", HOT_WATER, json!({ "value": 55 }))
        .await?;
    hub.until_it_is(HOT_WATER, "55").await?;
    hub.stop().await
}

#[tokio::test]
async fn features_come_and_go() -> TestResult {
    let (hub, portal) = signed_in().await?;
    let action = "hvac_action";
    hub.until_it_has(HEATING, action, json!("heating")).await?;
    let room = portal.with(|model| {
        let is_room = |one: &Value| one["feature"] == "heating.circuits.0.sensors.temperature.room";
        let place = model.features.iter().position(is_room)?;
        // Summer: the circuit rests, and says nothing about its programmes.
        model.features.retain(|one| {
            let name = one["feature"].as_str().unwrap_or_default();
            !name.contains(".programs.") && !name.contains("consumption.summary.heating")
        });
        model.set(
            "heating.circuits.0.operating.modes.active",
            "value",
            json!("dhw"),
        );
        model.set("heating.compressors.0", "active", json!(false));
        Some(place)
    });
    assert!(room.is_some());
    hub.until_it_is(HEATING, "off").await?;
    hub.until_it_has(HEATING, action, json!("off")).await?;
    assert_eq!(
        hub.attribute(HEATING, "supported_features"),
        json!(128 | 256)
    );
    let energy = "sensor.e3_vitocal_250a_electricity_for_heating_today";
    hub.until_it_is(energy, "unavailable").await?;
    // Heat for the rooms without its electricity would be too good.
    let ratio = "sensor.e3_vitocal_250a_heat_from_each_unit_of_electricity_today";
    hub.until_it_is(ratio, "unknown").await?;
    let why = hub
        .refused(
            "climate.set_temperature",
            HEATING,
            json!({ "temperature": 20 }),
        )
        .await;
    assert!(why.is_ok());
    portal.with(|model| model.features = winter().features);
    hub.until_it_is(HEATING, "auto").await?;
    hub.until_it_is(energy, "10").await?;
    portal.with(|model| {
        let errors = json!([{ "errorCode": "F.160", "timestamp": "2026-02-03T10:00:00Z" }]);
        model.set("device.messages.errors.raw", "entries", errors);
    });
    let fault = "binary_sensor.e3_vitocal_250a_fault";
    hub.until_it_is(fault, "on").await?;
    assert_eq!(hub.attribute(fault, "errors"), json!(["F.160"]));
    hub.stop().await
}

#[tokio::test]
async fn a_token_that_ended_is_renewed_without_a_word() -> TestResult {
    let (log, _guard) = Log::new();
    let (mut hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| {
        model.set("heating.dhw.temperature.main", "value", json!(51));
    });
    hub.until_it_is(HOT_WATER, "51").await?;
    // One that is about to end is renewed before it does.
    portal.with(|model| model.lasts = 30);
    hub.stop_adapter().await?;
    let path = hub.scratch.path().join(TOKENS);
    let mut tokens: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    tokens["until"] = json!(0);
    std::fs::write(&path, tokens.to_string())?;
    hub.start(config(&hub, &portal)).await?;
    hub.until_it_is(HOT_WATER, "51").await?;
    let now: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    let newest = portal.with(|model| model.tokens);
    assert!(newest >= 2);
    assert_eq!(now["refresh"], format!("refresh-{newest}"));
    assert_eq!(own(&log), Vec::<String>::new());
    hub.stop().await?;
    // Nothing that could be used by others is in any line, whoever wrote it.
    for line in log.lines() {
        for secret in ["access-", "refresh-", "code-", "Bearer"] {
            assert!(!line.contains(secret), "{line}");
        }
    }
    Ok(())
}

/// The first answer is 401 although the token should be good for an hour.
#[tokio::test]
async fn a_token_that_is_not_good_any_more_is_renewed_once() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    let path = hub.scratch.path().join(TOKENS);
    let mut hub = hub;
    hub.stop_adapter().await?;
    let mut tokens: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    tokens["access"] = json!("something-else");
    std::fs::write(&path, tokens.to_string())?;
    hub.start(config(&hub, &portal)).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    assert_eq!(portal.with(|model| model.tokens), 2);
    hub.stop().await
}

#[tokio::test]
async fn somebody_who_is_signed_out_is_told_and_can_sign_in_again() -> TestResult {
    let (log, _guard) = Log::new();
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| {
        model.is_signed_out = true;
        model.tokens += 1;
    });
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    let lines = own(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("not signed in"), "{lines:?}");
    // It waits for somebody, and asks nothing until then.
    let asked = || portal.with(|model| (model.questions.len(), model.token_requests));
    let before = asked();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(asked(), before);
    portal.with(|model| model.is_signed_out = false);
    sign_in(&hub, &portal).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    assert_eq!(own(&log).len(), 1);
    hub.stop().await
}

#[tokio::test]
async fn at_the_limit_the_home_waits_until_the_maker_answers_again() -> TestResult {
    let (log, _guard) = Log::new();
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    let reset = hub.home.clock().now().unix_timestamp() + 3 * 3600;
    let full = json!({
        "statusCode": 429, "errorType": "RATE_LIMIT_EXCEEDED",
        "extendedPayload": { "name": "ViCare day limit", "requestCountLimit": 1450, "limitReset": reset * 1000 },
    });
    portal.with(|model| {
        model.questions.clear();
        model.mood = Mood::Says(429, full.to_string());
    });
    portal
        .until("the limit", |model| !model.questions.is_empty())
        .await?;
    let why = hub
        .refused("number.set_value", HOT_WATER, json!({ "value": 55 }))
        .await?;
    assert!(
        why.contains("takes nothing more from your home until"),
        "{why}"
    );
    // Not one more question, and what was said last still counts.
    assert_eq!(portal.with(|model| model.questions.len()), 1);
    assert_eq!(portal.commands(), []);
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("50"));
    let lines = own(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("no questions left"), "{lines:?}");
    hub.stop().await
}

#[tokio::test]
async fn the_last_calls_are_for_people() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    let mut config = config(&hub, &portal);
    if let Some(maker) = &mut config.maker {
        maker.calls_in_ten_minutes = 20;
    }
    hub.start(config).await?;
    portal
        .until("eighteen questions", |model| model.questions.len() == 18)
        .await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    for value in [51, 52] {
        hub.call("number.set_value", HOT_WATER, json!({ "value": value }))
            .await?;
    }
    let why = hub
        .refused("number.set_value", HOT_WATER, json!({ "value": 53 }))
        .await?;
    assert!(why.contains("nothing more"), "{why}");
    assert_eq!(
        portal.with(|model| (model.questions.len(), model.commands.len())),
        (18, 2)
    );
    hub.stop().await
}

#[tokio::test]
async fn an_answer_that_makes_no_sense_changes_nothing() -> TestResult {
    let (log, _guard) = Log::new();
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    for mood in [
        Mood::Says(500, "{}".to_owned()),
        Mood::Says(200, "<html>".to_owned()),
        Mood::Says(200, "{\"data\": 7}".to_owned()),
        Mood::Endless,
    ] {
        portal.with(|model| {
            model.questions.clear();
            model.mood = mood.clone();
        });
        portal
            .until("two tries", |model| model.questions.len() >= 2)
            .await?;
        assert_eq!(hub.state(HOT_WATER).as_deref(), Some("50"), "{mood:?}");
    }
    let lines = own(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    portal.with(|model| {
        model.mood = Mood::Willing;
        model.set("heating.dhw.temperature.main", "value", json!(44));
    });
    hub.until_it_is(HOT_WATER, "44").await?;
    hub.stop().await
}

/// The maker takes half a minute for an answer about the heat pump, or gives
/// none. Whoever wants something does not wait behind that.
#[tokio::test]
async fn a_command_does_not_wait_behind_a_slow_answer() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| {
        model.questions.clear();
        model.mood = Mood::Silent;
    });
    portal
        .until("a question", |model| !model.questions.is_empty())
        .await?;
    let began = std::time::Instant::now();
    hub.call("number.set_value", HOT_WATER, json!({ "value": 55 }))
        .await?;
    assert!(began.elapsed() < Duration::from_secs(15));
    assert_eq!(portal.commands().len(), 1);
    hub.stop().await
}

#[tokio::test]
async fn it_can_be_stopped_while_the_maker_says_nothing() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| {
        model.questions.clear();
        model.mood = Mood::Silent;
    });
    portal
        .until("a question", |model| !model.questions.is_empty())
        .await?;
    let began = std::time::Instant::now();
    hub.stop().await?;
    assert!(began.elapsed() < Duration::from_secs(20));
    Ok(())
}

#[tokio::test]
async fn what_is_too_old_does_not_count() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    let mut config = config(&hub, &portal);
    config.pace.maker.stale = Duration::from_millis(500);
    hub.start(config).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| model.mood = Mood::Says(503, String::new()));
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    portal.with(|model| model.mood = Mood::Willing);
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_heat_pump_that_the_maker_does_not_reach_is_not_there() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| model.status = "Offline");
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    portal.with(|model| model.status = "Online");
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.stop().await
}

#[tokio::test]
async fn extra_heat_goes_back_by_way_of_the_maker_as_well() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(EXTRA, "off").await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    hub.until_it_is(EXTRA, "on").await?;
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("55"));
    hub.call("switch.turn_off", EXTRA, json!({})).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.until_it_is(EXTRA, "off").await?;
    let told: Vec<Value> = portal
        .commands()
        .into_iter()
        .map(|(_, body)| body["temperature"].clone())
        .collect();
    assert_eq!(told, [json!(55), json!(50)]);
    hub.stop().await
}

#[tokio::test]
async fn somebody_signs_in_with_the_address_from_the_browser() -> TestResult {
    let hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    let sign_in = SignIn::begin(&portal.settings(), hub.scratch.path())?;
    let other = SignIn::begin(&portal.settings(), hub.scratch.path())?;
    let back = portal.sign_in(sign_in.address())?;
    let of_another = portal.sign_in(other.address())?;
    let state = back.split_once("state=").ok_or("no state")?.1;
    for wrong in [
        "",
        "code-1",
        "http://localhost:4200/?code=code-1",
        &of_another,
        &format!("http://localhost:4200/?state={state}"),
    ] {
        let answer = sign_in.finish(wrong).await;
        assert!(
            matches!(answer, Err(SignInError::NotTheAnswer)),
            "{wrong}: {answer:?}"
        );
    }
    let refused = format!("http://localhost:4200/?error=access_denied&state={state}");
    assert!(matches!(
        sign_in.finish(&refused).await,
        Err(SignInError::NotAllowed)
    ));
    let path = hub.scratch.path().join(TOKENS);
    assert!(!path.exists());
    // With what a phone puts around it.
    sign_in.finish(&format!("  {back}#\n")).await?;
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o600
    );
    // Once is enough.
    assert!(matches!(
        sign_in.finish(&back).await,
        Err(SignInError::TooLate)
    ));
    let shown = format!("{sign_in:?}");
    for part in ["state", "challenge"] {
        let after = shown
            .split_once(&format!("{part}="))
            .map(|(_, after)| after);
        assert_eq!(after, None, "{shown}");
    }
    hub.stop().await
}

#[tokio::test]
async fn the_browser_can_come_back_to_the_hub() -> TestResult {
    let hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let hub_address = listener.local_addr()?;
    let mut settings = portal.settings();
    settings.redirect = format!("http://{hub_address}/");
    let sign_in = SignIn::begin(&settings, hub.scratch.path())?;
    let back = portal.sign_in(sign_in.address())?;
    let path = back
        .strip_prefix(&format!("http://{hub_address}"))
        .ok_or("another address")?
        .to_owned();
    let browser = async {
        for (asks, says) in [
            ("/favicon.ico".to_owned(), "404"),
            ("/?code=code-1&state=of-somebody-else".to_owned(), "400"),
            (path, "200"),
        ] {
            let mut line = TcpStream::connect(hub_address).await?;
            line.write_all(format!("GET {asks} HTTP/1.1\r\nHost: hub\r\n\r\n").as_bytes())
                .await?;
            let mut answer = String::new();
            line.read_to_string(&mut answer).await?;
            assert!(answer.starts_with(&format!("HTTP/1.1 {says} ")), "{answer}");
        }
        Ok::<_, TestError>(())
    };
    let listening = sign_in.listen(&listener, Duration::from_secs(20));
    let (hub_side, browser_side) =
        within("the sign-in", async { tokio::join!(listening, browser) }).await?;
    browser_side?;
    hub_side?;
    assert!(hub.scratch.path().join(TOKENS).exists());
    let nobody = SignIn::begin(&settings, hub.scratch.path())?;
    let nobody = nobody.listen(&listener, Duration::from_millis(20)).await;
    assert!(matches!(nobody, Err(SignInError::Nobody)));
    hub.stop().await
}

#[tokio::test]
async fn nothing_goes_to_the_maker_before_somebody_has_agreed() -> TestResult {
    let hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    let good = portal.settings();
    let mut nobody = good.clone();
    nobody.data_goes_to_the_maker = false;
    let mut nameless = good.clone();
    nameless.client_id = " ".to_owned();
    let mut open = good.clone();
    open.servers.api = "http://example.com/iot".to_owned();
    for (settings, wrong) in [
        (nobody, NoMaker::NobodyAgreed),
        (nameless, NoMaker::NoClient),
        (open, NoMaker::Address("http://example.com/iot".to_owned())),
    ] {
        let begun = SignIn::begin(&settings, hub.scratch.path());
        assert!(matches!(begun, Err(SignInError::NoMaker(ref why)) if *why == wrong));
        let mut config = config(&hub, &portal);
        config.maker = Some(settings);
        match HeatPumps::start(config, &hub.home).await {
            Err(NotStarted::Maker(why)) => assert_eq!(why, wrong),
            Err(other) => return Err(other.into()),
            Ok(_) => return Err(format!("{wrong} was not noticed").into()),
        }
    }
    assert_eq!(portal.with(|model| model.questions.len()), 0);
    // By default nobody has.
    let settings: cave_home_hvac::home::MakerSettings =
        serde_json::from_value(json!({ "client_id": "x" }))?;
    assert!(!settings.data_goes_to_the_maker);
    assert!(settings.servers.api.starts_with("https://"));
    hub.stop().await
}

/// RFC 6749 leaves it to the maker whether the token for that is a new one too.
#[tokio::test]
async fn tokens_can_be_renewed_with_the_same_one_again() -> TestResult {
    let (mut hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| model.is_rotating = false);
    let path = hub.scratch.path().join(TOKENS);
    for tokens in [2, 3] {
        hub.stop_adapter().await?;
        let mut saved: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        saved["until"] = json!(0);
        std::fs::write(&path, saved.to_string())?;
        // Somebody has copied it carelessly.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
        portal.with(|model| model.questions.clear());
        hub.start(config(&hub, &portal)).await?;
        hub.until_it_is(HOT_WATER, "50").await?;
        assert_eq!(portal.with(|model| model.tokens), tokens);
    }
    hub.stop().await
}

#[tokio::test]
async fn a_sign_in_is_for_one_client_and_one_owner() -> TestResult {
    let (log, _guard) = Log::new();
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    let path = hub.scratch.path().join(TOKENS);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
    let mut config = config(&hub, &portal);
    if let Some(maker) = &mut config.maker {
        maker.client_id = "another".to_owned();
    }
    hub.start(config).await?;
    within("a line in the log", async {
        while own(&log).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    assert!(own(&log)[0].contains("not signed in"));
    assert_eq!(portal.with(|model| model.token_requests), 1);
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o600
    );
    hub.stop().await
}

#[tokio::test]
async fn the_pauses_grow_while_the_maker_does_not_answer() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    portal.with(|model| model.mood = Mood::Says(503, String::new()));
    let mut config = config(&hub, &portal);
    config.pace.first_pause = Duration::from_millis(40);
    config.pace.longest_pause = Duration::from_secs(60);
    hub.start(config).await?;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    // At 0, 40, 120, 280, 600 and 1240 milliseconds, and not every 40.
    let asked = portal.with(|model| model.questions.len());
    assert!((2..=6).contains(&asked), "{asked}");
    hub.stop().await
}

/// With a look every hour, somebody who has changed something still sees it
/// soon.
#[tokio::test]
async fn after_a_command_the_home_looks_at_once() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    let mut config = config(&hub, &portal);
    config.pace.maker.every = Some(Duration::from_secs(3600));
    config.pace.maker.who_is_there = Duration::from_secs(3600);
    hub.start(config).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.call("number.set_value", HOT_WATER, json!({ "value": 55 }))
        .await?;
    hub.until_it_is(HOT_WATER, "55").await?;
    // Who is there, how it was, and how it is now.
    assert_eq!(portal.with(|model| model.questions.len()), 3);
    hub.stop().await
}

/// The first answers after a command may still say how it was before.
#[tokio::test]
async fn a_change_that_is_late_is_looked_for_again() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    portal.with(|model| model.is_prompt = false);
    let mut config = config(&hub, &portal);
    config.pace.maker.every = Some(Duration::from_secs(3600));
    config.pace.maker.who_is_there = Duration::from_secs(3600);
    config.pace.maker.after_a_change = Duration::from_millis(200);
    hub.start(config).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.call("number.set_value", HOT_WATER, json!({ "value": 55 }))
        .await?;
    portal
        .until("a look that is too early", |model| {
            model.questions.len() == 3
        })
        .await?;
    portal.with(|model| model.set("heating.dhw.temperature.main", "value", json!(55)));
    hub.until_it_is(HOT_WATER, "55").await?;
    hub.stop().await
}

/// The maker may say how it was for a minute after a command.
#[tokio::test]
async fn off_and_on_again_does_not_wait_for_the_maker() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HEATING, "auto").await?;
    portal.with(|model| model.is_prompt = false);
    hub.call("climate.turn_off", HEATING, json!({})).await?;
    hub.call(
        "climate.set_hvac_mode",
        HEATING,
        json!({ "hvac_mode": "auto" }),
    )
    .await?;
    let told: Vec<Value> = portal
        .commands()
        .into_iter()
        .map(|(_, body)| body["mode"].clone())
        .collect();
    assert_eq!(told, [json!("standby"), json!("dhwAndHeating")]);
    hub.stop().await
}

/// Two looks may be further apart than an answer counts otherwise.
#[tokio::test]
async fn between_two_looks_the_heat_pump_is_there() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    let mut config = config(&hub, &portal);
    config.pace.maker.every = Some(Duration::from_millis(400));
    config.pace.maker.stale = Duration::from_millis(50);
    hub.start(config).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    let mut changes = Changes::of(&hub.home);
    portal.with(|model| model.questions.clear());
    let looks = |model: &crate::portal::Model| {
        let is_look = |one: &&String| one.starts_with("/features");
        model.questions.iter().filter(is_look).count() >= 2
    };
    portal.until("two looks", looks).await?;
    assert_eq!(changes.so_far(HOT_WATER), Vec::<String>::new());
    hub.stop().await
}

/// The home has used its share of the questions. What is left is of no use to
/// anybody if the heat pump is not there.
#[tokio::test]
async fn with_the_last_questions_people_reach_the_heat_pump() -> TestResult {
    let (log, _guard) = Log::new();
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    let mut config = config(&hub, &portal);
    config.pace.maker.stale = Duration::from_millis(100);
    if let Some(maker) = &mut config.maker {
        maker.calls_in_ten_minutes = 20;
    }
    hub.start(config).await?;
    portal
        .until("eighteen questions", |model| model.questions.len() == 18)
        .await?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(hub.state(HOT_WATER).as_deref(), Some("50"));
    hub.call("number.set_value", HOT_WATER, json!({ "value": 52 }))
        .await?;
    assert_eq!(portal.commands().len(), 1);
    let lines = own(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("for what you want"), "{lines:?}");
    hub.stop().await
}

#[tokio::test]
async fn somebody_can_sign_out() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.settings().sign_out(hub.scratch.path())?;
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    assert!(!hub.scratch.path().join(TOKENS).exists());
    let asked = || portal.with(|model| (model.questions.len(), model.token_requests));
    let before = asked();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(asked(), before);
    // Nobody is signed in: that is all right as well.
    portal.settings().sign_out(hub.scratch.path())?;
    sign_in(&hub, &portal).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.stop().await
}

/// Files can be changed by hand.
#[tokio::test]
async fn odd_numbers_in_the_files_do_no_harm() -> TestResult {
    let (mut hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.stop_adapter().await?;
    let path = hub.scratch.path().join(TOKENS);
    let mut tokens: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    tokens["until"] = json!(i64::MIN);
    std::fs::write(&path, tokens.to_string())?;
    let window = json!({ "opened": i64::MAX, "calls": 5 });
    let calls = json!({ "short": window, "day": window, "closed_until": 0 });
    let path = hub.scratch.path().join("heat-pump-calls.json");
    std::fs::write(path, calls.to_string())?;
    hub.start(config(&hub, &portal)).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.stop().await
}

/// The circuit rests and the hot water goes on: that is off already, and is not
/// made more off.
#[tokio::test]
async fn a_circuit_that_is_off_in_its_own_way_stays_so() -> TestResult {
    let mut model = winter();
    model.set(
        "heating.circuits.0.operating.modes.active",
        "value",
        json!("dhw"),
    );
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(model).await?;
    sign_in(&hub, &portal).await?;
    hub.start(config(&hub, &portal)).await?;
    hub.until_it_is(HEATING, "off").await?;
    hub.call("climate.turn_off", HEATING, json!({})).await?;
    assert_eq!(portal.commands(), []);
    hub.stop().await
}

/// The home has used its share, and somebody has set it in the maker's app
/// since the last look.
#[tokio::test]
async fn what_is_wished_does_not_go_by_an_old_answer() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    let mut config = config(&hub, &portal);
    config.pace.maker.stale = Duration::from_millis(100);
    if let Some(maker) = &mut config.maker {
        maker.calls_in_ten_minutes = 200;
    }
    config.pace.maker.every = Some(Duration::from_millis(5));
    hub.start(config).await?;
    portal
        .until("the share of the home", |model| {
            model.questions.len() == 180
        })
        .await?;
    portal.with(|model| {
        let mode = "heating.circuits.0.operating.modes.active";
        model.set(mode, "value", json!("standby"));
        model.set("heating.dhw.temperature.main", "value", json!(40));
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let auto = json!({ "hvac_mode": "auto" });
    hub.call("climate.set_hvac_mode", HEATING, auto).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    hub.call("number.set_value", HOT_WATER, json!({ "value": 50 }))
        .await?;
    let told = portal.commands();
    let bodies: Vec<&Value> = told.iter().map(|(_, body)| body).collect();
    assert_eq!(
        bodies,
        [
            &json!({ "mode": "dhwAndHeating" }),
            &json!({ "temperature": 50 })
        ]
    );
    // And what has become of it is seen without waiting for the next window.
    hub.call("number.set_value", HOT_WATER, json!({ "value": 53 }))
        .await?;
    hub.until_it_is(HOT_WATER, "53").await?;
    hub.stop().await
}

/// A heat pump has more than one word for off. The one that says it wins, and not
/// the one for a cool night.
#[tokio::test]
async fn off_is_standby_where_there_is_one() -> TestResult {
    let mut model = winter();
    let mode = "heating.circuits.0.operating.modes.active";
    let words = json!({ "enum": ["forcedReduced", "dhw", "standby", "dhwAndHeating"] });
    model.offer(mode, "setMode", "mode", &words);
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(model).await?;
    sign_in(&hub, &portal).await?;
    hub.start(config(&hub, &portal)).await?;
    hub.until_it_is(HEATING, "auto").await?;
    hub.call("climate.turn_off", HEATING, json!({})).await?;
    let told: Vec<Value> = portal
        .commands()
        .into_iter()
        .map(|(_, body)| body)
        .collect();
    assert_eq!(told, [json!({ "mode": "standby" })]);
    hub.stop().await
}

/// The compressor says what it runs for, each maker in its own spelling.
#[tokio::test]
async fn the_compressor_says_whether_it_cools() -> TestResult {
    let (hub, portal) = signed_in().await?;
    let activity = "sensor.e3_vitocal_250a_activity";
    for (phase, runs, action, shown) in [
        ("cooling", true, "cooling", Some("cooling")),
        ("heating", true, "heating", Some("heating")),
        ("passive-defrost", true, "defrosting", Some("defrosting")),
        ("Pause", false, "idle", Some("off")),
        // It runs, whatever it calls that.
        ("ready", true, "heating", None),
        ("something new", true, "heating", None),
    ] {
        portal.with(|model| {
            model.set("heating.compressors.0", "phase", json!(phase));
            model.set("heating.compressors.0", "active", json!(runs));
        });
        hub.until_it_has(HEATING, "hvac_action", json!(action))
            .await?;
        if let Some(shown) = shown {
            hub.until_it_is(activity, shown).await?;
        }
    }
    hub.stop().await
}

/// Whoever looks at the settings hears of it, also when the home does not run.
#[tokio::test]
async fn a_sign_in_that_has_ended_is_known_after_a_restart() -> TestResult {
    let (log, _guard) = Log::new();
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    let (settings, folder) = (portal.settings(), hub.scratch.path().to_owned());
    assert_eq!(settings.signed_in(&folder), SignedIn::Never);
    sign_in(&hub, &portal).await?;
    assert_eq!(settings.signed_in(&folder), SignedIn::Yes);
    let mut another = settings.clone();
    another.client_id = "another".to_owned();
    assert_eq!(another.signed_in(&folder), SignedIn::Never);
    let path = folder.join(TOKENS);
    let mut tokens: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    tokens["until"] = json!(0);
    tokens["refresh"] = json!("one that has ended");
    std::fs::write(&path, tokens.to_string())?;
    hub.start(config(&hub, &portal)).await?;
    within("the end of the sign-in", async {
        while settings.signed_in(&folder) != SignedIn::Ended {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    hub.stop_adapter().await?;
    assert!(own(&log)[0].contains("`cave-home vicare sign-in`"));
    // The maker is not asked about it again.
    let asked = portal.with(|model| model.token_requests);
    hub.start(config(&hub, &portal)).await?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(portal.with(|model| model.token_requests), asked);
    sign_in(&hub, &portal).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.stop().await
}

#[tokio::test]
async fn the_sign_in_can_lie_somewhere_else() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    let mut settings = portal.settings();
    settings.token_file = Some("of-the-maker.json".into());
    let sign_in = SignIn::begin(&settings, hub.scratch.path())?;
    sign_in.finish(&portal.sign_in(sign_in.address())?).await?;
    let folder = hub.scratch.path().to_owned();
    assert!(folder.join("of-the-maker.json").exists());
    assert!(!folder.join(TOKENS).exists());
    let config = HeatPumpConfig {
        maker: Some(settings.clone()),
        ..config(&hub, &portal)
    };
    hub.start(config).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    settings.sign_out(&folder)?;
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    hub.stop().await
}

/// Somebody has set it in the maker's app while the home saved its questions, and
/// that stays.
#[tokio::test]
async fn the_way_back_does_not_go_by_an_old_answer() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    let mut config = config(&hub, &portal);
    config.pace.maker.stale = Duration::from_millis(100);
    if let Some(maker) = &mut config.maker {
        maker.calls_in_ten_minutes = 100;
    }
    config.pace.maker.every = Some(Duration::from_millis(5));
    hub.start(config).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    let wish = json!({ "duration": "00:00:08", "hot_water": 55 });
    hub.call("heat_pump.extra_heat", EXTRA, wish).await?;
    hub.until_it_is(EXTRA, "on").await?;
    portal
        .until("the share of the home", |model| {
            // The command was one of the calls.
            model.questions.len() + model.commands.len() == 90
        })
        .await?;
    portal.with(|model| model.set("heating.dhw.temperature.main", "value", json!(42)));
    hub.until_it_is(HOT_WATER, "42").await?;
    hub.until_it_is(EXTRA, "off").await?;
    assert_eq!(portal.commands().len(), 1);
    hub.stop().await
}

/// Something is wrong at the maker, and nobody has ended the sign-in.
#[tokio::test]
async fn a_fault_of_the_maker_does_not_end_the_sign_in() -> TestResult {
    let (mut hub, portal) = signed_in().await?;
    let (settings, folder) = (portal.settings(), hub.scratch.path().to_owned());
    hub.until_it_is(HOT_WATER, "50").await?;
    // It does not take what it has handed out just before.
    let refused = json!({ "statusCode": 401, "error": "UNAUTHORIZED" });
    portal.with(|model| model.mood = Mood::Says(401, refused.to_string()));
    portal
        .until("new tokens, twice", |model| model.token_requests >= 3)
        .await?;
    assert_eq!(settings.signed_in(&folder), SignedIn::Yes);
    portal.with(|model| {
        model.mood = Mood::Willing;
        model.set("heating.dhw.temperature.main", "value", json!(51));
    });
    hub.until_it_is(HOT_WATER, "51").await?;
    // Or it hands out none, and does not say that this one is of no use.
    hub.stop_adapter().await?;
    let path = folder.join(TOKENS);
    let mut tokens: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    tokens["until"] = json!(0);
    std::fs::write(&path, tokens.to_string())?;
    let asked = portal.with(|model| {
        model.token_error = Some("invalid_request");
        model.set("heating.dhw.temperature.main", "value", json!(52));
        model.token_requests
    });
    hub.start(config(&hub, &portal)).await?;
    portal
        .until("two tries", |model| model.token_requests >= asked + 2)
        .await?;
    assert_eq!(settings.signed_in(&folder), SignedIn::Yes);
    portal.with(|model| model.token_error = None);
    hub.until_it_is(HOT_WATER, "52").await?;
    hub.stop().await
}

/// The first account was the wrong one.
#[tokio::test]
async fn whoever_signs_in_again_counts_at_once() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| model.good_from = Some(1));
    let access = |model: &crate::portal::Model| model.last_access.clone();
    assert_eq!(portal.with(|model| access(model)), "access-1");
    sign_in(&hub, &portal).await?;
    portal
        .until("the new account", |model| model.last_access == "access-2")
        .await?;
    // And out and in again, faster than the home looks.
    portal.settings().sign_out(hub.scratch.path())?;
    sign_in(&hub, &portal).await?;
    portal
        .until("the last account", |model| model.last_access == "access-3")
        .await?;
    portal.with(|model| {
        model.questions.clear();
        model.set("heating.dhw.temperature.main", "value", json!(51));
    });
    hub.until_it_is(HOT_WATER, "51").await?;
    assert_eq!(portal.with(|model| access(model)), "access-3");
    hub.stop().await
}

/// 21 is how warm it is to be, and not how much warmer.
#[tokio::test]
async fn the_rooms_get_a_few_degrees_warmer_at_most() -> TestResult {
    let hub = Hub::empty().await?;
    for (degrees, is_fine) in [(5.0, true), (5.5, false), (21.0, false)] {
        let mut config = HeatPumpConfig::new(hub.scratch.path());
        config.extra_heat.rooms_by = degrees;
        match HeatPumps::start(config, &hub.home).await {
            Ok(running) => {
                assert!(is_fine, "{degrees}");
                running.stop().await;
            }
            Err(NotStarted::ExtraHeat) => assert!(!is_fine, "{degrees}"),
            Err(other) => return Err(other.into()),
        }
    }
    hub.stop().await
}

/// The disk is full. What is in the file is worth nothing any more then, and what
/// the home knows goes on.
#[tokio::test]
async fn new_tokens_that_cannot_be_saved_count_all_the_same() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    let path = hub.scratch.path().join(TOKENS);
    let mut tokens: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    tokens["until"] = json!(0);
    std::fs::write(&path, tokens.to_string())?;
    let in_the_way = hub.scratch.path().join(format!(".{TOKENS}.unfinished"));
    std::fs::create_dir(in_the_way)?;
    hub.start(config(&hub, &portal)).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| model.set("heating.dhw.temperature.main", "value", json!(51)));
    hub.until_it_is(HOT_WATER, "51").await?;
    assert_eq!(portal.with(|model| model.token_requests), 2);
    hub.stop().await
}

/// The tokens in the file, and `until` when they are good.
fn good_until(hub: &Hub, until: i64) -> Result<Value, TestError> {
    let path = hub.scratch.path().join(TOKENS);
    let mut tokens: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    tokens["until"] = json!(until);
    std::fs::write(&path, tokens.to_string())?;
    Ok(tokens)
}

/// The disk was full once, and is not any more.
#[tokio::test]
async fn new_tokens_are_saved_as_soon_as_there_is_room() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    good_until(&hub, 0)?;
    let in_the_way = hub.scratch.path().join(format!(".{TOKENS}.unfinished"));
    std::fs::create_dir(&in_the_way)?;
    hub.start(config(&hub, &portal)).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    std::fs::remove_dir(in_the_way)?;
    // The maker ends the token before its time, and hands out another one.
    let old = json!({ "error": "EXPIRED TOKEN" }).to_string();
    portal.with(|model| model.mood = Mood::Says(401, old));
    portal
        .until("another renewal", |model| model.token_requests >= 3)
        .await?;
    portal.with(|model| model.mood = Mood::Willing);
    portal.with(|model| model.set("heating.dhw.temperature.main", "value", json!(51)));
    hub.until_it_is(HOT_WATER, "51").await?;
    hub.stop_adapter().await?;
    let saved: Value = serde_json::from_slice(&std::fs::read(hub.scratch.path().join(TOKENS))?)?;
    let newest = portal.with(|model| model.tokens);
    assert_eq!(saved["refresh"], json!(format!("refresh-{newest}")));
    hub.stop().await
}

/// The new account has another heat pump.
#[tokio::test]
async fn the_heat_pump_of_another_account_is_found_at_once() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    let mut config = config(&hub, &portal);
    config.pace.maker.who_is_there = Duration::from_secs(3600);
    hub.start(config).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| model.gateway = Some("7571381000000002"));
    sign_in(&hub, &portal).await?;
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    hub.until("the other heat pump", |hub| {
        hub.home.devices().list().len() == 2
    })
    .await?;
    hub.stop().await
}

/// Somebody has put a copy of the file back.
#[tokio::test]
async fn the_same_sign_in_counts_when_it_comes_back() -> TestResult {
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    let path = hub.scratch.path().join(TOKENS);
    let copy = std::fs::read(&path)?;
    portal.settings().sign_out(hub.scratch.path())?;
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    std::fs::write(&path, copy)?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.stop().await
}

/// What the log says about an account that is of no use, once.
#[tokio::test]
async fn an_account_without_a_heat_pump_is_a_line_in_the_log() -> TestResult {
    let (log, _guard) = Log::new();
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    portal.with(|model| {
        model.gateway = None;
        model.questions.clear();
    });
    let lists = |model: &crate::portal::Model| {
        let is_list = |one: &&String| one.starts_with("/equipment");
        model.questions.iter().filter(is_list).count() >= 3
    };
    portal.until("three lists", lists).await?;
    let lines = own(&log);
    let lines = lines
        .iter()
        .filter(|line| line.contains("has no heat pump"));
    assert_eq!(lines.count(), 1);
    hub.stop().await
}

/// It answers, and that is a no.
#[tokio::test]
async fn a_maker_that_refuses_is_not_one_that_does_not_answer() -> TestResult {
    let (log, _guard) = Log::new();
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    // It says which heat pumps there are, and not how they are.
    portal.with(|model| {
        model.not_paid_for = Some("/features");
        model.questions.clear();
    });
    let refused = |model: &crate::portal::Model| {
        let is_look = |one: &&String| one.starts_with("/features");
        model.questions.iter().filter(is_look).count() >= 5
    };
    portal.until("five looks", refused).await?;
    let lines = own(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("does not let your home see"), "{lines:?}");
    hub.stop().await
}

/// That is one line as well, and no reason to ask again and again which there are.
#[tokio::test]
async fn one_heat_pump_of_two_that_is_refused_is_told_once() -> TestResult {
    let (log, _guard) = Log::new();
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    portal.with(|model| model.another = Some("1"));
    let mut config = config(&hub, &portal);
    config.pace.maker.who_is_there = Duration::from_secs(3600);
    sign_in(&hub, &portal).await?;
    hub.start(config).await?;
    let count = |model: &crate::portal::Model, what: &str| {
        let questions = model.questions.iter();
        questions.filter(|one| one.contains(what)).count()
    };
    portal
        .until("ten looks at each", |model| {
            count(model, "/devices/0/") >= 10 && count(model, "/devices/1/") >= 10
        })
        .await?;
    assert_eq!(portal.with(|model| count(model, "/equipment/")), 2);
    hub.until_it_is(HOT_WATER, "50").await?;
    let lines = own(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("does not let your home see"), "{lines:?}");
    hub.stop().await
}

/// Nobody can set it back then, and somebody may burn their hands.
#[tokio::test]
async fn a_sign_in_that_ends_during_extra_heat_is_told_with_that() -> TestResult {
    let (log, _guard) = Log::new();
    let (hub, portal) = signed_in().await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    hub.call("switch.turn_on", EXTRA, json!({})).await?;
    portal.with(|model| {
        model.is_signed_out = true;
        model.tokens += 1;
    });
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    let lines = own(&log);
    let is_told = |line: &String| line.contains("stays as warm as it is");
    assert!(lines.iter().any(is_told), "{lines:?}");
    hub.stop().await
}

/// The same when the sign-in has ended while the home was off: then nobody has said
/// yet which heat pumps there are. What was raised is in the file.
#[tokio::test]
async fn a_sign_in_that_ended_while_the_home_was_off_is_told_with_that() -> TestResult {
    for is_warmer in [true, false] {
        let (log, _guard) = Log::new();
        let (mut hub, portal) = signed_in().await?;
        hub.until_it_is(HOT_WATER, "50").await?;
        if is_warmer {
            hub.call("switch.turn_on", EXTRA, json!({})).await?;
        }
        hub.stop_adapter().await?;
        portal.with(|model| {
            model.is_signed_out = true;
            model.tokens += 1;
        });
        hub.start(config(&hub, &portal)).await?;
        within("the line about the sign-in", async {
            while !own(&log).iter().any(|line| line.contains("not signed in")) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        let lines = own(&log);
        let told = lines
            .iter()
            .filter(|line| line.contains("stays as warm as it is"));
        assert_eq!(told.count(), usize::from(is_warmer), "{lines:?}");
        hub.stop().await?;
    }
    Ok(())
}

/// It is not the internet, and pasting it again does not help.
#[tokio::test]
async fn a_client_that_the_maker_does_not_like_is_told() -> TestResult {
    let hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    let sign_in = SignIn::begin(&portal.settings(), hub.scratch.path())?;
    let address = portal.sign_in(sign_in.address())?;
    portal.with(|model| model.token_error = Some("invalid_request"));
    let why = sign_in.finish(&address).await.err().ok_or("it works")?;
    assert!(matches!(why, SignInError::Odd), "{why:?}");
    assert!(why.to_string().contains("`client_id`"), "{why}");
    hub.stop().await
}

/// The maker takes the question for new tokens, and does not answer. The program
/// does not wait for ten seconds when it is stopped.
#[tokio::test]
async fn a_stop_does_not_wait_long_for_the_maker() -> TestResult {
    let (log, _guard) = Log::new();
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    good_until(&hub, 0)?;
    let silent = TcpListener::bind("127.0.0.1:0").await?;
    let mut config = config(&hub, &portal);
    if let Some(maker) = &mut config.maker {
        maker.servers.token = format!("http://{}/token", silent.local_addr()?);
    }
    hub.start(config).await?;
    let _open = within("the question", silent.accept()).await??;
    let begun = std::time::Instant::now();
    hub.stop_adapter().await?;
    assert!(begun.elapsed() < Duration::from_millis(9500));
    let lines = own(&log);
    assert!(lines[0].contains("sign in again with"), "{lines:?}");
    hub.stop().await
}

/// The last tokens could not be saved, and are over as well: then that is in the
/// file, and not that somebody is signed in.
#[tokio::test]
async fn an_end_is_known_also_after_a_full_disk() -> TestResult {
    let mut hub = Hub::empty().await?;
    let portal = Portal::open(winter()).await?;
    sign_in(&hub, &portal).await?;
    good_until(&hub, 0)?;
    let folder = hub.scratch.path().to_owned();
    let in_the_way = folder.join(format!(".{TOKENS}.unfinished"));
    std::fs::create_dir(&in_the_way)?;
    hub.start(config(&hub, &portal)).await?;
    hub.until_it_is(HOT_WATER, "50").await?;
    std::fs::remove_dir(in_the_way)?;
    portal.with(|model| {
        model.is_signed_out = true;
        model.tokens += 1;
    });
    hub.until_it_is(HOT_WATER, "unavailable").await?;
    assert_eq!(portal.settings().signed_in(&folder), SignedIn::Ended);
    hub.stop().await
}
