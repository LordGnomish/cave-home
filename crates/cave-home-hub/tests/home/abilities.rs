// SPDX-License-Identifier: Apache-2.0
//! What a device can do is known also while nobody knows how it is.
//!
//! Home Assistant has it in the state of an entity that is not available, and
//! keeps it over a restart: `__async_calculate_state` in `helpers/entity.py`,
//! `RegistryEntry` and its `write_unavailable_state` in
//! `helpers/entity_registry.py`, and the `capability_attributes` of the
//! components.

use crate::support::{OneDevice, Scratch, TestError, TestResult, WAIT, entity, notes, within};
use cave_home_hub::command::{Command, Lock, TurnOn};
use cave_home_hub::feature::{alarm_control_panel, climate, cover, fan, light, lock, valve};
use cave_home_hub::{Attributes, FILE_NAME, Home, Refused};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::sleep;

/// The file with what the devices can do.
const ABILITIES: &str = "what-devices-can-do.json";

/// The names and values in `values`.
fn all(values: &Value) -> Attributes {
    let values = values.as_object().into_iter().flatten();
    values
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// A domain, a state, what the entity can do, and what it says besides about how
/// it is.
type Thing = (&'static str, &'static str, Value, Value);

/// One thing of nearly every kind.
fn things() -> Vec<Thing> {
    [in_a_room(), around_the_house()].concat()
}

fn in_a_room() -> Vec<Thing> {
    vec![
        (
            "light",
            "on",
            json!({
                "supported_features": 44, "supported_color_modes": ["color_temp", "hs"],
                "min_color_temp_kelvin": 2200, "max_color_temp_kelvin": 6500,
                "effect_list": ["Candle", "Sea"],
            }),
            json!({ "brightness": 90, "color_mode": "hs", "hs_color": [30, 90], "effect": "Sea" }),
        ),
        (
            "climate",
            "heat",
            json!({
                "supported_features": 1023, "hvac_modes": ["off", "heat"], "min_temp": 5,
                "max_temp": 28, "target_temp_step": 0.5, "min_humidity": 35, "max_humidity": 60,
                "target_humidity_step": 5, "fan_modes": ["low"], "preset_modes": ["away"],
                "swing_modes": ["on"], "swing_horizontal_modes": ["left"],
                "temperature_unit": "°C",
            }),
            json!({
                "temperature": 21, "current_temperature": 19.5, "hvac_action": "heating",
                "fan_mode": "low", "preset_mode": "away", "humidity": 40,
            }),
        ),
        (
            "fan",
            "on",
            json!({ "supported_features": 63, "percentage_step": 25, "preset_modes": ["night"] }),
            json!({ "percentage": 50, "preset_mode": "night", "oscillating": true }),
        ),
        (
            "cover",
            "open",
            json!({
                "supported_features": 15 | cover::SPEED, "device_class": "blind",
                "supported_speeds": ["slow"], "open_tilt_position": 50,
                "closed_tilt_positions": [0, 100], "tilt_start_angle": -90,
                "tilt_end_angle": 90,
            }),
            json!({ "current_position": 40, "current_tilt_position": 10 }),
        ),
        (
            "lock",
            "locked",
            json!({ "supported_features": 1, "code_format": "^[0-9]{4}$" }),
            json!({ "changed_by": "Ada" }),
        ),
        (
            "alarm_control_panel",
            "disarmed",
            json!({ "supported_features": 3, "code_format": "number", "code_arm_required": false }),
            json!({ "changed_by": "Ada" }),
        ),
        (
            "number",
            "7",
            json!({ "min": -10, "max": 10, "step": 0.5, "mode": "slider", "icon": "mdi:sofa" }),
            json!({ "last_set_by": "Ada" }),
        ),
        (
            "select",
            "wool",
            json!({ "options": ["wool", "cotton"] }),
            json!({ "remaining": 12 }),
        ),
        (
            "text",
            "milk",
            json!({ "min": 1, "max": 20, "pattern": "[a-z]*", "mode": "text" }),
            json!({ "last_set_by": "Ada" }),
        ),
    ]
}

fn around_the_house() -> Vec<Thing> {
    vec![
        (
            "siren",
            "off",
            json!({ "supported_features": 31, "available_tones": ["bell", "horn"] }),
            json!({ "battery": 80 }),
        ),
        // `mode` is how this one is, and not how somebody sets it.
        (
            "humidifier",
            "on",
            json!({
                "supported_features": 1, "min_humidity": 35, "max_humidity": 80,
                "target_humidity_step": 5, "available_modes": ["quiet"],
            }),
            json!({ "humidity": 50, "current_humidity": 43, "mode": "quiet" }),
        ),
        (
            "water_heater",
            "eco",
            json!({
                "supported_features": 7, "min_temp": 40, "max_temp": 65, "target_temp_step": 1,
                "operation_list": ["eco", "boost"], "temperature_unit": "°C",
            }),
            json!({ "temperature": 55, "current_temperature": 48, "operation_mode": "eco" }),
        ),
        (
            "media_player",
            "playing",
            json!({
                "supported_features": 67_588, "source_list": ["Radio"],
                "sound_mode_list": ["Film"], "device_class": "speaker",
            }),
            json!({ "volume_level": 0.4, "source": "Radio", "media_title": "News" }),
        ),
        (
            "vacuum",
            "docked",
            json!({ "supported_features": 8240, "fan_speed_list": ["soft"] }),
            json!({ "fan_speed": "soft", "battery_level": 80 }),
        ),
        (
            "weather",
            "rainy",
            json!({
                "supported_features": 3, "temperature_unit": "°C", "pressure_unit": "hPa",
                "wind_speed_unit": "km/h", "visibility_unit": "km", "precipitation_unit": "mm",
                "attribution": "Somebody",
            }),
            json!({ "temperature": 4.5, "humidity": 80, "last_answer": "2027-01-05" }),
        ),
        // `min` and `max` are how cold and how warm it was today.
        (
            "sensor",
            "21.5",
            json!({
                "device_class": "temperature", "unit_of_measurement": "°C",
                "state_class": "measurement",
            }),
            json!({ "min": 17.5, "max": 23 }),
        ),
        // The washing machine, which is in one of these states.
        (
            "sensor",
            "spin",
            json!({ "device_class": "enum", "options": ["wash", "spin"], "icon": "mdi:tshirt" }),
            json!({ "supported_color_modes": ["hs"], "preset_modes": ["wool"] }),
        ),
        (
            "event",
            "2026-02-03T07:00:00+00:00",
            json!({ "event_types": ["press", "hold"], "device_class": "button" }),
            json!({ "event_type": "press" }),
        ),
        (
            "binary_sensor",
            "on",
            json!({ "device_class": "window" }),
            json!({ "options": ["on", "off"], "code_format": "number" }),
        ),
    ]
}

/// What the state of `id` is, and what stands in it besides its name.
fn seen(home: &Home, id: &str) -> Result<(String, Value), TestError> {
    let state = home.states().get(id).ok_or("no state")?;
    let mut looks = json!(state.attributes);
    let name = looks
        .as_object_mut()
        .and_then(|looks| looks.remove("friendly_name"));
    assert_eq!(name, Some(json!("Thing")), "{id}");
    Ok((state.state, looks))
}

/// The state of a device that is away, or back, or was there before a restart,
/// says what it can do and nothing about how it was.
#[tokio::test]
async fn what_a_device_can_do_stays_while_nobody_knows_how_it_is() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut ids = Vec::new();
    for (number, (domain, state, can, is)) in things().into_iter().enumerate() {
        let thing = home.add(entity(domain, &number.to_string(), "Thing"), None)?;
        let id = thing.id().ok_or("no id")?;
        ids.push(id.clone());
        assert_eq!(seen(&home, &id)?, ("unknown".to_owned(), json!({})));
        let mut looks = all(&can);
        looks.extend(all(&is));
        thing.report(state, looks.clone())?;
        assert_eq!(seen(&home, &id)?, (state.to_owned(), json!(looks)));

        thing.set_available(false)?;
        assert_eq!(seen(&home, &id)?, ("unavailable".to_owned(), can.clone()));
        thing.set_available(true)?;
        assert_eq!(seen(&home, &id)?, ("unknown".to_owned(), can));
    }
    home.stop().await?;

    let home = scratch.home()?;
    for (number, (domain, state, can, _)) in things().into_iter().enumerate() {
        let id = ids[number].clone();
        let mut restored = can.clone();
        restored["restored"] = json!(true);
        assert_eq!(seen(&home, &id)?, ("unavailable".to_owned(), restored));
        let thing = home.add(entity(domain, &number.to_string(), "Thing"), None)?;
        assert_eq!(seen(&home, &id)?, ("unknown".to_owned(), can));

        // It has become another device: what it says now is what counts. A
        // cover that does not say can be opened, closed and stopped.
        thing.report(state, Attributes::new())?;
        thing.set_available(false)?;
        let nothing = if domain == "cover" {
            json!({ "supported_features": cover::OPEN | cover::CLOSE | cover::STOP })
        } else {
            json!({})
        };
        assert_eq!(seen(&home, &id)?, ("unavailable".to_owned(), nothing));
    }
    Ok(())
}

/// A device that nobody could reach for a moment.
fn is_back(device: &OneDevice) -> TestResult {
    device.home.set_available(&device.id, false)?;
    device.home.set_available(&device.id, true)?;
    Ok(())
}

/// Somebody has switched a lamp off at the wall and on again, and wants it red
/// before it has said how it is.
#[tokio::test]
async fn a_device_that_is_back_is_asked_for_what_it_could_do_before() -> TestResult {
    let position = cover::OPEN | cover::CLOSE | cover::SET_POSITION;
    for (domain, state, looks, service, data) in [
        (
            "light",
            "on",
            json!({ "supported_color_modes": ["xy"], "supported_features": light::TRANSITION }),
            "turn_on",
            json!({ "hs_color": [0, 100], "brightness_pct": 40, "transition": 2 }),
        ),
        (
            "light",
            "off",
            json!({ "supported_color_modes": ["color_temp"], "min_color_temp_kelvin": 2700 }),
            "turn_on",
            json!({ "rgb_color": [255, 180, 107] }),
        ),
        (
            "climate",
            "heat",
            json!({ "supported_features": climate::TARGET_TEMPERATURE, "max_temp": 40 }),
            "set_temperature",
            json!({ "temperature": 38 }),
        ),
        (
            "climate",
            "heat",
            json!({ "hvac_modes": ["off", "heat"] }),
            "set_hvac_mode",
            json!({ "hvac_mode": "off" }),
        ),
        (
            "fan",
            "on",
            json!({ "supported_features": fan::TURN_ON | fan::PRESET_MODE, "preset_modes": ["night"] }),
            "turn_on",
            json!({ "preset_mode": "night" }),
        ),
        (
            "cover",
            "open",
            json!({ "supported_features": position, "current_position": 100 }),
            "set_cover_position",
            json!({ "position": 50 }),
        ),
        // It says that it can be moved to a position by saying where it is.
        (
            "cover",
            "open",
            json!({ "current_position": 100 }),
            "set_cover_position",
            json!({ "position": 50 }),
        ),
        (
            "valve",
            "open",
            json!({ "supported_features": valve::OPEN | valve::CLOSE }),
            "close_valve",
            json!({}),
        ),
        (
            "lock",
            "locked",
            json!({ "supported_features": lock::OPEN }),
            "open",
            json!({}),
        ),
        (
            "alarm_control_panel",
            "disarmed",
            json!({ "supported_features": alarm_control_panel::ARM_HOME, "code_arm_required": false }),
            "alarm_arm_home",
            json!({}),
        ),
        (
            "select",
            "wool",
            json!({ "options": ["wool", "cotton"] }),
            "select_option",
            json!({ "option": "cotton" }),
        ),
        (
            "number",
            "-5",
            json!({ "min": -10, "max": 10 }),
            "set_value",
            json!({ "value": -7 }),
        ),
    ] {
        let mut device = OneDevice::new(domain)?;
        device.says(state, &looks)?;
        let before = device.asks(service, &data).await?;
        is_back(&device)?;
        let after = device.asks(service, &data).await;
        let after = after.map_err(|error| format!("{domain}.{service} {data}: {error}"))?;
        assert_eq!(after, before, "{domain}.{service} {data}");
    }
    Ok(())
}

/// The other way round: nor is it asked for what it has said it cannot do. A
/// spring closes this gate, and the motor only opens it.
#[tokio::test]
async fn a_device_that_is_back_is_not_asked_for_what_it_cannot_do() -> TestResult {
    let code = json!({ "code_format": "^[0-9]{4}$" });
    for (domain, state, looks, service, data) in [
        (
            "cover",
            "open",
            json!({ "supported_features": cover::OPEN }),
            "close_cover",
            json!({}),
        ),
        ("lock", "locked", code, "unlock", json!({})),
        (
            "number",
            "4",
            json!({ "min": 1, "max": 5 }),
            "set_value",
            json!({ "value": 80 }),
        ),
        (
            "text",
            "milk",
            json!({ "max": 8 }),
            "set_value",
            json!({ "value": "milk and bread" }),
        ),
    ] {
        let device = OneDevice::new(domain)?;
        device.says(state, &looks)?;
        let before = device.refuses(service, &data).await?;
        is_back(&device)?;
        assert_eq!(device.refuses(service, &data).await?, before, "{domain}");
    }
    let mut door = OneDevice::new("lock")?;
    door.says("locked", &json!({ "code_format": "^[0-9]{4}$" }))?;
    is_back(&door)?;
    let opened = door.asks("unlock", &json!({ "code": "2580" })).await?;
    assert!(
        matches!(opened, Command::Lock(Lock::Unlock, Some(_))),
        "{opened:?}"
    );
    Ok(())
}

/// Add an entity of `domain` that says `looks`. Returns its id and what it is
/// asked for.
fn add(
    home: &Home,
    domain: &str,
    name: &str,
    looks: &Value,
) -> Result<(String, UnboundedReceiver<Command>), TestError> {
    let (control, asked) = notes();
    let id = home.add_entity(entity(domain, name, name), control)?;
    home.report(&id, "off", all(looks))?;
    Ok((id, asked))
}

/// Both heaters go down for the night. That the radio of one of them has just
/// come back is no reason to leave the other one warm.
#[tokio::test]
async fn a_device_that_is_back_keeps_no_other_from_being_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let looks = json!({ "supported_features": climate::TARGET_TEMPERATURE });
    let (hall, mut in_the_hall) = add(&home, "climate", "hall", &looks)?;
    let (attic, mut in_the_attic) = add(&home, "climate", "attic", &looks)?;
    home.set_available(&attic, false)?;
    home.set_available(&attic, true)?;
    let data = json!({ "entity_id": [attic, hall], "temperature": 17 });
    let services = home.services();
    services
        .call("climate", "set_temperature", Some(data), None, false)
        .await?;
    assert_eq!(in_the_hall.try_recv()?, in_the_attic.try_recv()?);
    Ok(())
}

/// The hub starts again, after an update say, and a rule wants the lamp orange
/// as soon as it is found.
#[tokio::test]
async fn a_lamp_from_before_a_restart_is_asked_for_a_colour_at_once() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    add(
        &home,
        "light",
        "lamp",
        &json!({ "supported_color_modes": ["hs"] }),
    )?;
    home.stop().await?;

    let home = scratch.home()?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "lamp", "lamp"), control)?;
    let data = json!({ "entity_id": lamp, "hs_color": [30, 90] });
    let services = home.services();
    services
        .call("light", "turn_on", Some(data), None, false)
        .await?;
    let command = asked.try_recv()?;
    assert!(
        matches!(command, Command::TurnOn(TurnOn { color: Some(_), .. })),
        "{command:?}"
    );
    Ok(())
}

/// What a thing is and can do is what its adapter has said last, whatever the
/// state is. A bell that is announced once more without its picture has none, and
/// nobody knows when it was pressed. In Home Assistant that comes with every state
/// from the entity as it is now, and never from the state before it
/// (`__async_calculate_state`, `helpers/entity.py`).
#[tokio::test]
async fn a_report_says_everything_anew_whatever_the_state_is() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let bell = home.add(entity("button", "1", "Thing"), None)?;
    let id = bell.id().ok_or("no id")?;
    let (first, then) = (json!({ "icon": "mdi:star", "a": 1 }), json!({ "a": 1 }));
    for looks in [&first, &then] {
        bell.report("unknown", all(looks))?;
        assert_eq!(seen(&home, &id)?, ("unknown".to_owned(), looks.clone()));
    }
    bell.set_available(false)?;
    assert_eq!(seen(&home, &id)?, ("unavailable".to_owned(), json!({})));

    // The word is one that a device has said, and so is what comes with it.
    let blind = home.add(entity("cover", "1", "Thing"), None)?;
    let id = blind.id().ok_or("no id")?;
    let can = json!({ "supported_features": 3, "device_class": "blind" });
    let less = json!({ "supported_features": cover::OPEN });
    for state in ["unknown", "unavailable", "open"] {
        blind.report("open", all(&can))?;
        blind.report(state, all(&less))?;
        assert_eq!(seen(&home, &id)?, (state.to_owned(), less.clone()));
        blind.set_available(false)?;
        blind.set_available(true)?;
        assert_eq!(seen(&home, &id)?, ("unknown".to_owned(), less.clone()));
    }
    // It is what a restart brings back as well.
    home.stop().await?;
    let home = scratch.home()?;
    home.add(entity("cover", "1", "Thing"), None)?;
    assert_eq!(seen(&home, &id)?, ("unknown".to_owned(), less));
    Ok(())
}

/// Somebody has taken the code off the lock at the front door. Nobody has to type
/// it any more, although the lock has not said yet whether it is locked.
#[tokio::test]
async fn a_lock_that_wants_no_code_any_more_is_asked_without_one() -> TestResult {
    let mut door = OneDevice::new("lock")?;
    let four = json!({ "code_format": r"^\d{4}$", "supported_features": 0 });
    door.says("locked", &four)?;
    let said = door.refuses("unlock", &json!({})).await?;
    assert!(said.contains("needs a `code`"), "{said}");
    door.says("unknown", &json!({ "supported_features": 0 }))?;
    let command = door.asks("unlock", &json!({})).await?;
    assert_eq!(command, Command::Lock(Lock::Unlock, None));
    is_back(&door)?;
    let command = door.asks("unlock", &json!({})).await?;
    assert_eq!(command, Command::Lock(Lock::Unlock, None));
    Ok(())
}

/// Whoever adds a thing that somebody has removed adds another one.
#[tokio::test]
async fn what_is_removed_is_forgotten() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let lamp = entity("light", "1", "Thing");
    let id = home.add_entity(lamp.clone(), None)?;
    home.report(
        &id,
        "on",
        all(&json!({ "supported_color_modes": ["brightness"] })),
    )?;
    home.remove_entity(&id)?;
    assert_eq!(home.add_entity(lamp.clone(), None)?, id);
    assert_eq!(seen(&home, &id)?, ("unknown".to_owned(), json!({})));
    home.stop().await?;
    let home = scratch.home()?;
    home.add_entity(lamp, None)?;
    assert_eq!(seen(&home, &id)?, ("unknown".to_owned(), json!({})));
    Ok(())
}

// ---- the file ------------------------------------------------------------------------------

/// A home with a lamp that has said what it can do, after its stop.
async fn with_a_lamp() -> Result<(Scratch, PathBuf), TestError> {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let lamp = home.add_entity(entity("light", "1", "Thing"), None)?;
    let can = json!({ "supported_color_modes": ["hs"], "effect_list": ["Candle"] });
    home.report(&lamp, "on", all(&can))?;
    home.stop().await?;
    let path = scratch.path().join(ABILITIES);
    Ok((scratch, path))
}

/// A person looks after the names and the rooms, and what a lamp can do is not
/// to stand between them.
#[tokio::test]
async fn what_devices_can_do_has_a_file_of_its_own() -> TestResult {
    let (scratch, path) = with_a_lamp().await?;
    let names = fs::read_to_string(scratch.path().join(FILE_NAME))?;
    assert!(!names.contains("Candle"), "{names}");
    assert!(names.contains("\"version\": 1"), "{names}");
    let written: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
    let lamp = json!({
        "platform": "test", "domain": "light", "unique_id": "1",
        "can": { "supported_color_modes": ["hs"], "effect_list": ["Candle"] },
    });
    assert_eq!(written, json!({ "version": 1, "entities": [lamp] }));
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);

    // The lamp says the same again, and is away for a while.
    let before = (fs::metadata(&path)?.ino(), fs::read(&path)?);
    let home = scratch.home()?;
    let lamp = home.add(entity("light", "1", "Thing"), None)?;
    let can = json!({ "supported_color_modes": ["hs"], "effect_list": ["Candle"] });
    lamp.report("off", all(&can))?;
    lamp.set_available(false)?;
    home.stop().await?;
    assert_eq!((fs::metadata(&path)?.ino(), fs::read(&path)?), before);

    // It has become a lamp that can do nothing but go on and off.
    let home = scratch.home()?;
    let lamp = home.add(entity("light", "1", "Thing"), None)?;
    lamp.report("off", Attributes::new())?;
    home.stop().await?;
    let written: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
    assert_eq!(written, json!({ "version": 1, "entities": [] }));
    Ok(())
}

/// A player may say something else about itself with every song. That is no reason
/// to write a file each time: what is in it is said again after a restart. A name
/// that a person has given is not.
#[tokio::test]
async fn what_a_device_can_do_is_not_written_as_soon_as_a_name_is() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let lamp = home.add(entity("light", "1", "Lamp"), None)?;
    lamp.report("on", all(&json!({ "effect_list": ["Candle"] })))?;
    let names = scratch.path().join(FILE_NAME);
    let abilities = scratch.path().join(ABILITIES);
    let begun = Instant::now();
    while !names.exists() {
        assert!(begun.elapsed() < WAIT, "the name is not there");
        sleep(Duration::from_millis(20)).await;
    }
    sleep(Duration::from_millis(300)).await;
    assert!(!abilities.exists());
    home.stop().await?;
    assert!(fs::read_to_string(&abilities)?.contains("Candle"));
    Ok(())
}

/// Every device says the same again with its first report, so nothing is lost
/// with this file, and no home stays out of use for it.
#[tokio::test]
async fn a_file_that_cannot_be_read_is_no_reason_not_to_start() -> TestResult {
    let (scratch, path) = with_a_lamp().await?;
    let whole = fs::read_to_string(&path)?;
    let other_version = whole.replace("\"version\": 1", "\"version\": 2");
    let other_version = other_version.replace("\"version\":1", "\"version\":2");
    assert_ne!(other_version, whole);
    for content in [
        "",
        "what devices can do",
        &whole[..20],
        "[]",
        &other_version,
    ] {
        fs::write(&path, content)?;
        let home = scratch.home()?;
        let from_before = ("unavailable".to_owned(), json!({ "restored": true }));
        assert_eq!(seen(&home, "light.thing")?, from_before, "{content}");
        let lamp = home.add(entity("light", "1", "Thing"), None)?;
        assert_eq!(
            seen(&home, "light.thing")?,
            ("unknown".to_owned(), json!({}))
        );
        let can = json!({ "supported_color_modes": ["hs"], "effect_list": ["Candle"] });
        lamp.report("on", all(&can))?;
        home.stop().await?;
        assert_eq!(fs::read_to_string(&path)?, whole, "{content}");
    }
    // Something else is in its place, and stays there.
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    let home = scratch.home()?;
    home.areas().create("Kitchen")?;
    home.stop().await?;
    assert_eq!(scratch.home()?.areas().list().len(), 1);
    assert!(path.is_dir());
    // Nobody writes into this one, and whoever reads it would wait for ever.
    fs::remove_dir(&path)?;
    nix::unistd::mkfifo(&path, nix::sys::stat::Mode::S_IRWXU)?;
    let config = scratch.config();
    let start = tokio::task::spawn_blocking(move || Home::start(config).map(drop));
    within(start).await???;
    Ok(())
}

/// Somebody has put an older copy of the names back. The id is that of another
/// thing now.
#[tokio::test]
async fn the_file_speaks_only_for_the_thing_it_names() -> TestResult {
    for (from, to) in [
        ("\"unique_id\": \"1\"", "\"unique_id\": \"2\""),
        ("\"platform\": \"test\"", "\"platform\": \"other\""),
        ("\"domain\": \"light\"", "\"domain\": \"switch\""),
    ] {
        let (scratch, path) = with_a_lamp().await?;
        let written: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
        let written = serde_json::to_string_pretty(&written)?;
        assert!(written.contains(from), "{written}");
        fs::write(&path, written.replace(from, to))?;
        let home = scratch.home()?;
        let from_before = ("unavailable".to_owned(), json!({ "restored": true }));
        assert_eq!(seen(&home, "light.thing")?, from_before, "{to}");
    }
    // How a lamp is, is nothing that it can do, whoever has written it there.
    let (scratch, path) = with_a_lamp().await?;
    let written = fs::read_to_string(&path)?.replace("effect_list", "brightness");
    fs::write(&path, written)?;
    let restored = json!({ "supported_color_modes": ["hs"], "restored": true });
    assert_eq!(
        seen(&scratch.home()?, "light.thing")?,
        ("unavailable".to_owned(), restored)
    );
    Ok(())
}

/// Nobody speaks for the lamp yet, and its abilities are no reason to let
/// somebody.
#[tokio::test]
async fn a_lamp_from_before_is_not_there_until_it_is_added() -> TestResult {
    let (scratch, _) = with_a_lamp().await?;
    let home = scratch.home()?;
    let lamp = "light.thing";
    let not_added = Err(Refused::NotAdded(lamp.to_owned()));
    assert_eq!(home.report(lamp, "on", Attributes::new()), not_added);
    let data = json!({ "entity_id": lamp, "hs_color": [30, 90] });
    let services = home.services();
    services
        .call("light", "turn_on", Some(data), None, false)
        .await?;
    assert!(home.states().is_state(lamp, "unavailable"));
    Ok(())
}
