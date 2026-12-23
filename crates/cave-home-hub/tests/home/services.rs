// SPDX-License-Identifier: Apache-2.0
//! The services of the home, which are those of Home Assistant. What it does
//! is quoted from its source (Apache-2.0), release 2026.5.2: `helpers/service.py`,
//! `helpers/config_validation.py`, `components/light/__init__.py`,
//! `components/switch/__init__.py`, `components/homeassistant/__init__.py`.

use crate::support::{Scratch, TestError, TestResult, attributes, entity, notes, within};
use cave_home_hub::command::TurnOn;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, Event, HassError, Home, ListenerHandle,
};
use serde_json::{Value, json};
use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use tokio::sync::Barrier;
use tokio::sync::mpsc::UnboundedReceiver;

/// Switch on, as the device likes.
const ON: Command = Command::ON;

/// Switch on with `brightness`, which is not 0.
fn on(brightness: u8) -> Command {
    Command::TurnOn(TurnOn {
        brightness: NonZeroU8::new(brightness),
        ..TurnOn::default()
    })
}

/// Call `service`, `light.turn_on` say, with `data`.
async fn call(home: &Home, service: &str, data: Value) -> Result<(), HassError> {
    let (domain, service) = service.split_once('.').unwrap_or_default();
    let services = home.services();
    services
        .call(domain, service, Some(data), None, false)
        .await
        .map(drop)
}

/// Everything `asked` has been asked for since the last look.
fn since(asked: &mut UnboundedReceiver<Command>) -> Vec<Command> {
    std::iter::from_fn(|| asked.try_recv().ok()).collect()
}

/// Add an entity of `domain` that is there and called `name`. Returns its id
/// and what it is asked for.
fn add(
    home: &Home,
    domain: &str,
    name: &str,
) -> Result<(String, UnboundedReceiver<Command>), TestError> {
    let (control, asked) = notes();
    let id = home.add_entity(entity(domain, name, name), control)?;
    home.report(&id, "off", Attributes::new())?;
    Ok((id, asked))
}

/// The service calls the home hears of from now on, as `domain.service` and
/// the ids they are for.
fn calls(home: &Home) -> (ListenerHandle, Receiver<(String, Value)>) {
    let (sender, heard) = channel();
    let listening = home.bus().async_listen_dyn(
        "call_service",
        Arc::new(move |event: &Event| {
            let name = |key: &str| event.data[key].as_str().unwrap_or_default().to_owned();
            let service = format!("{}.{}", name("domain"), name("service"));
            let _ = sender.send((service, event.data["service_data"]["entity_id"].clone()));
        }),
    );
    (listening, heard)
}

#[tokio::test]
async fn a_service_asks_the_device_and_the_state_follows_its_report() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (lamp, mut asked) = add(&home, "light", "lamp")?;
    let data = || json!({ "entity_id": lamp.as_str() });

    call(&home, "light.turn_on", data()).await?;
    assert_eq!(since(&mut asked), [ON]);
    // The lamp has been asked, and has not said that it is on.
    assert!(home.states().is_state(&lamp, "off"));
    home.report(&lamp, "on", Attributes::new())?;
    assert!(home.states().is_state(&lamp, "on"));

    call(&home, "light.turn_off", data()).await?;
    assert_eq!(since(&mut asked), [Command::OFF]);
    assert!(home.states().is_state(&lamp, "on"));
    Ok(())
}

/// `LightEntity.async_toggle` and `ToggleEntity.async_toggle`: off if it is
/// on, on if it is not, or if nobody knows.
#[tokio::test]
async fn a_toggle_goes_by_the_state_the_device_has_reported() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    for domain in ["light", "switch"] {
        let toggle = format!("{domain}.toggle");
        let (control, mut asked) = notes();
        let id = home.add_entity(entity(domain, "1", "thing"), control)?;
        let data = || json!({ "entity_id": id.as_str() });
        call(&home, &toggle, data()).await?;
        assert_eq!(since(&mut asked), [ON], "{domain}: nobody knows");
        home.report(&id, "on", Attributes::new())?;
        call(&home, &toggle, data()).await?;
        // The report of that is still on its way.
        call(&home, &toggle, data()).await?;
        assert_eq!(since(&mut asked), [Command::OFF, Command::OFF]);
        home.report(&id, "off", Attributes::new())?;
        call(&home, &toggle, data()).await?;
        assert_eq!(since(&mut asked), [ON]);
    }
    // A light may be given its brightness on the way: only when it goes on.
    let data = || json!({ "entity_id": "light.thing", "brightness": 40 });
    let (control, mut asked) = notes();
    home.add_entity(entity("light", "1", "thing"), control)?;
    call(&home, "light.toggle", data()).await?;
    assert_eq!(since(&mut asked), [on(40)]);
    home.report("light.thing", "on", attributes([("brightness", json!(40))]))?;
    call(&home, "light.toggle", data()).await?;
    assert_eq!(since(&mut asked), [Command::OFF]);
    Ok(())
}

/// `VALID_BRIGHTNESS`: a whole number, 0 to 255, what is beyond is cut off.
/// `VALID_BRIGHTNESS_PCT` and `preprocess_turn_on_alternatives`: 0 to 100,
/// `round(255 * brightness_pct / 100)`, which in Python goes to the even
/// neighbour of two. "If brightness is set to 0, this service will turn the
/// light off" (`async_handle_light_on_service`).
#[tokio::test]
async fn brightness_is_a_number_or_a_part_of_a_hundred() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (lamp, mut asked) = add(&home, "light", "lamp")?;
    let cases = [
        ("brightness", json!(1), on(1)),
        ("brightness", json!(128), on(128)),
        ("brightness", json!(255), on(255)),
        ("brightness", json!(256), on(255)),
        ("brightness", json!(1e300), on(255)),
        ("brightness", json!(12.9), on(12)),
        ("brightness", json!(0.9), Command::OFF),
        ("brightness", json!(0), Command::OFF),
        ("brightness", json!(-5), Command::OFF),
        ("brightness_pct", json!(100), on(255)),
        ("brightness_pct", json!(90), on(230)),  // 229.5
        ("brightness_pct", json!(70), on(178)),  // 178.5
        ("brightness_pct", json!(50), on(128)),  // 127.5
        ("brightness_pct", json!(30), on(76)),   // 76.5
        ("brightness_pct", json!(33.3), on(85)), // 84.915
        ("brightness_pct", json!(1), on(3)),     // 2.55
        ("brightness_pct", json!(0.1), Command::OFF),
        ("brightness_pct", json!(0), Command::OFF),
        // `vol.Coerce` takes text with a number in it, as a file has it when
        // the number is in quotes.
        ("brightness", json!("128"), on(128)),
        ("brightness", json!(" 300 "), on(255)),
        ("brightness", json!("0"), Command::OFF),
        ("brightness_pct", json!("50"), on(128)),
        ("brightness_pct", json!("33.3"), on(85)),
    ];
    for (name, value, expected) in cases {
        let data = json!({ "entity_id": lamp.as_str(), name: value });
        for service in ["light.turn_on", "light.toggle"] {
            call(&home, service, data.clone()).await?;
            assert_eq!(
                since(&mut asked),
                std::slice::from_ref(&expected),
                "{service} {data}"
            );
        }
    }
    Ok(())
}

/// The schemas take nothing they do not know (`make_entity_service_schema`,
/// `vol.PREVENT_EXTRA`), and a call that they refuse is no call.
#[tokio::test]
async fn a_call_that_is_not_valid_is_refused_and_nobody_is_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (_lamp, mut lamp) = add(&home, "light", "lamp")?;
    let (_plug, mut plug) = add(&home, "switch", "plug")?;
    let (_listening, heard) = calls(&home);
    let with = |key: &str, value: Value| json!({ "entity_id": "light.lamp", key: value });
    let cases = [
        ("light.turn_on", Value::Null),
        ("light.turn_on", json!({})),
        ("light.turn_on", json!("light.lamp")),
        ("light.turn_on", json!(["light.lamp"])),
        ("light.turn_on", json!({ "entity_id": null })),
        ("light.turn_on", json!({ "entity_id": 5 })),
        (
            "light.turn_on",
            json!({ "entity_id": { "id": "light.lamp" } }),
        ),
        ("light.turn_on", json!({ "entity_id": "" })),
        ("light.turn_on", json!({ "entity_id": "lamp" })),
        (
            "light.turn_on",
            json!({ "entity_id": "light.lamp,, light.other" }),
        ),
        (
            "light.turn_on",
            json!({ "entity_id": ["light.lamp", "the lamp"] }),
        ),
        ("light.turn_on", json!({ "entity_id": ["light.lamp", 5] })),
        // Only alone.
        ("light.turn_on", json!({ "entity_id": ["all"] })),
        // `int` takes no text with a point in it.
        ("light.turn_on", with("brightness", json!("12.9"))),
        ("light.turn_on", with("brightness", json!("nan"))),
        ("light.turn_on", with("brightness", json!("bright"))),
        ("light.turn_on", with("brightness", json!(""))),
        // Python takes it for 1.
        ("light.turn_on", with("brightness", json!(true))),
        ("light.turn_on", with("brightness", Value::Null)),
        ("light.turn_on", with("brightness_pct", json!(100.5))),
        ("light.turn_on", with("brightness_pct", json!(-1))),
        ("light.turn_on", with("brightness_pct", json!("nan"))),
        ("light.turn_on", with("brightness_pct", json!("inf"))),
        (
            "light.turn_on",
            json!({ "entity_id": "light.lamp", "brightness": 5, "brightness_pct": 5 }),
        ),
        ("light.turn_on", with("colour", json!("red"))),
        ("light.turn_off", with("brightness", json!(5))),
        (
            "switch.turn_on",
            json!({ "entity_id": "switch.plug", "brightness": 5 }),
        ),
        ("switch.toggle", json!({})),
        ("homeassistant.turn_on", json!({ "entity_id": "the lamp" })),
        ("homeassistant.turn_on", json!({ "entity_id": "all" })),
        ("homeassistant.turn_off", json!([])),
    ];
    for (service, data) in cases {
        let refused = call(&home, service, data.clone()).await;
        let Err(HassError::ServiceValidationError(message)) = refused else {
            return Err(format!("{service} {data}: {refused:?}").into());
        };
        assert!(message.starts_with(service), "{message}");
        assert_eq!(since(&mut lamp), [], "{service} {data}");
        assert_eq!(since(&mut plug), [], "{service} {data}");
        assert_eq!(heard.try_iter().count(), 0, "{service} {data}");
    }
    // It says what it does not take.
    let refused = call(&home, "light.turn_on", with("profile", json!("relax"))).await;
    let message = refused.err().ok_or("it was called")?.to_string();
    assert!(message.contains("`profile`"), "{message}");
    Ok(())
}

/// `comp_entity_ids`: one id, several with commas between them, a list, `all`
/// or `none`, in small letters or not. A set, so nobody is asked twice.
#[tokio::test]
async fn a_call_is_for_one_entity_or_several_or_all_of_the_domain() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (_, mut a) = add(&home, "light", "a")?;
    let (_, mut b) = add(&home, "light", "b")?;
    let (_, mut plug) = add(&home, "switch", "plug")?;
    let cases = [
        (json!("light.a"), 1, 0),
        (json!(["light.b"]), 0, 1),
        (json!("light.a, LIGHT.B "), 1, 1),
        (json!(["light.a", "Light.b", "light.a"]), 1, 1),
        (json!("all"), 1, 1),
        (json!("ALL"), 1, 1),
        (json!("none"), 0, 0),
        (json!([]), 0, 0),
    ];
    for (ids, for_a, for_b) in cases {
        call(&home, "light.turn_on", json!({ "entity_id": ids })).await?;
        assert_eq!(since(&mut a), vec![ON; for_a], "{ids}");
        assert_eq!(since(&mut b), vec![ON; for_b], "{ids}");
        assert_eq!(since(&mut plug), [], "{ids}");
    }
    Ok(())
}

/// `_resolve_entity_service_call_entities` takes the entities of the domain
/// that are available, logs which others were named, and the call goes on.
#[tokio::test]
async fn what_is_not_there_is_left_out_and_the_others_are_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    home.add_entity(entity("light", "before", "before"), notes().0)?;
    home.stop().await?;

    let home = scratch.home()?;
    let (_, mut lamp) = add(&home, "light", "lamp")?;
    let (gone, mut away) = add(&home, "light", "gone")?;
    let (_, mut plug) = add(&home, "switch", "plug")?;
    home.set_available(&gone, false)?;
    let named = [
        "light.ghost",
        "switch.plug",
        "light.gone",
        "light.before",
        "light.lamp",
    ];
    for ids in [json!(named), json!(named[..4]), json!("all")] {
        for service in ["light.turn_on", "light.toggle", "light.turn_off"] {
            call(&home, service, json!({ "entity_id": ids })).await?;
        }
        let expected = if ids == json!(named[..4]) {
            vec![]
        } else {
            vec![ON, ON, Command::OFF]
        };
        assert_eq!(since(&mut lamp), expected, "{ids}");
    }
    assert_eq!(since(&mut away), []);
    assert_eq!(since(&mut plug), []);

    // It is back, though nobody knows its state yet.
    home.set_available(&gone, true)?;
    call(&home, "light.turn_on", json!({ "entity_id": gone })).await?;
    assert_eq!(since(&mut away), [ON]);
    Ok(())
}

/// A device that cannot be asked.
struct Broken;

impl Control for Broken {
    fn command(&self, _command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async { Err(ControlError::Unreachable("its cable is out".to_owned())) })
    }
}

/// `_async_handle_entity_calls` asks all of them and raises an error of one
/// afterwards.
#[tokio::test]
async fn a_device_that_cannot_be_asked_fails_the_call_and_not_the_others() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (_, mut lamp) = add(&home, "light", "lamp")?;
    home.add_entity(entity("light", "broken", "broken"), Some(Arc::new(Broken)))?;
    let data = json!({ "entity_id": ["light.broken", "light.lamp"] });
    let error = call(&home, "light.turn_on", data)
        .await
        .err()
        .ok_or("it was asked")?;
    let message = error.to_string();
    assert!(message.contains("light.broken"), "{message}");
    assert!(message.contains("its cable is out"), "{message}");
    assert!(!message.contains("light.lamp"), "{message}");
    assert_eq!(since(&mut lamp), [ON]);
    Ok(())
}

/// Like an entity without the features a service needs (`ServiceNotSupported`
/// in `_resolve_entity_service_call_entities`): an error if it was named, and
/// then nobody is asked; left out of `all`.
#[tokio::test]
async fn an_entity_without_a_way_to_its_device_cannot_be_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (_, mut lamp) = add(&home, "light", "lamp")?;
    home.add_entity(entity("light", "led", "led"), None)?;
    let data = json!({ "entity_id": ["light.lamp", "light.led"] });
    let error = call(&home, "light.turn_on", data)
        .await
        .err()
        .ok_or("it was asked")?;
    assert!(error.to_string().contains("light.led"), "{error}");
    assert_eq!(since(&mut lamp), []);
    call(&home, "light.turn_on", json!({ "entity_id": "all" })).await?;
    assert_eq!(since(&mut lamp), [ON]);
    Ok(())
}

/// Every device that could not be asked is in the error, in the same order at
/// each call.
#[tokio::test]
async fn the_error_names_all_devices_that_could_not_be_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    for name in ["d", "b", "a", "c"] {
        home.add_entity(entity("light", name, name), Some(Arc::new(Broken)))?;
    }
    let data = json!({ "entity_id": "all" });
    let error = call(&home, "light.turn_off", data)
        .await
        .err()
        .ok_or("they were asked")?;
    let expected = ["a", "b", "c", "d"]
        .map(|name| format!("light.{name}: the device cannot be reached: its cable is out"))
        .join("; ");
    assert_eq!(error.to_string(), expected);
    Ok(())
}

/// The general services as well, whatever kinds of devices those are.
#[tokio::test]
async fn a_general_service_names_all_devices_that_could_not_be_asked() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    for (domain, name) in [("light", "b"), ("switch", "plug"), ("light", "a")] {
        home.add_entity(entity(domain, name, name), Some(Arc::new(Broken)))?;
    }
    let away = |id: &str| format!("{id}: the device cannot be reached: its cable is out");
    for (ids, expected) in [
        (vec!["switch.plug"], vec!["switch.plug"]),
        (
            vec!["switch.plug", "light.b", "light.a"],
            vec!["light.a", "light.b", "switch.plug"],
        ),
    ] {
        let data = json!({ "entity_id": ids });
        let failed = call(&home, "homeassistant.turn_off", data).await;
        let said = failed.err().map(|error| error.to_string());
        let expected: Vec<String> = expected.into_iter().map(away).collect();
        assert_eq!(said, Some(expected.join("; ")));
    }
    // One is out of reach, and the other one takes no colour.
    let data = json!({ "entity_id": ["light.a", "switch.plug"], "color_name": "red" });
    let failed = call(&home, "homeassistant.turn_on", data).await;
    let said = failed.err().map(|error| error.to_string());
    let expected = away("light.a") + "; switch.turn_on does not take `color_name`";
    assert_eq!(said, Some(expected));
    Ok(())
}

/// A device that has been asked when another one has been too.
struct Together(Arc<Barrier>);

impl Control for Together {
    fn command(&self, _command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async {
            self.0.wait().await;
            Ok(())
        })
    }
}

#[tokio::test]
async fn devices_are_asked_at_the_same_time() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let both = Arc::new(Barrier::new(2));
    home.add_entity(
        entity("light", "1", "one"),
        Some(Arc::new(Together(both.clone()))),
    )?;
    home.add_entity(
        entity("switch", "2", "two"),
        Some(Arc::new(Together(both.clone()))),
    )?;
    home.add_entity(
        entity("light", "3", "three"),
        Some(Arc::new(Together(both))),
    )?;
    within(call(&home, "light.turn_on", json!({ "entity_id": "all" }))).await??;
    let data = json!({ "entity_id": ["light.one", "switch.two"] });
    within(call(&home, "homeassistant.turn_on", data)).await??;
    Ok(())
}

/// `async_handle_turn_service`: one call for each domain that has the service,
/// with the entities of that domain; the rest is logged.
#[tokio::test]
async fn the_general_services_pass_the_call_on_to_the_domains() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (_, mut lamp) = add(&home, "light", "lamp")?;
    let (_, mut plug) = add(&home, "switch", "plug")?;
    home.add_entity(entity("sensor", "1", "meter"), None)?;
    let (_listening, heard) = calls(&home);
    let ids = [
        "switch.plug",
        "sensor.meter",
        "light.lamp",
        "light.ghost",
        "homeassistant.home",
    ];
    for (service, expected) in [("turn_on", ON), ("toggle", ON), ("turn_off", Command::OFF)] {
        let general = format!("homeassistant.{service}");
        call(&home, &general, json!({ "entity_id": ids })).await?;
        assert_eq!(since(&mut lamp), std::slice::from_ref(&expected));
        assert_eq!(since(&mut plug), [expected]);
        let calls: Vec<(String, Value)> = heard.try_iter().collect();
        let passed_on = [
            (
                format!("light.{service}"),
                json!(["light.ghost", "light.lamp"]),
            ),
            (format!("switch.{service}"), json!(["switch.plug"])),
        ];
        assert_eq!(calls[0].0, general);
        assert_eq!(calls[1..], passed_on);
    }

    // What else is in the call goes with it, and has to fit.
    let data = json!({ "entity_id": "light.lamp", "brightness": 7 });
    call(&home, "homeassistant.turn_on", data).await?;
    assert_eq!(since(&mut lamp), [on(7)]);
    let data = json!({ "entity_id": "light.lamp, switch.plug", "brightness": 7 });
    assert!(call(&home, "homeassistant.turn_on", data).await.is_err());
    assert_eq!(since(&mut lamp), [on(7)]);
    assert_eq!(since(&mut plug), []);

    // For nobody: "cannot be called without a target", which is logged.
    for data in [Value::Null, json!({}), json!({ "entity_id": [] })] {
        call(&home, "homeassistant.turn_on", data).await?;
    }
    assert_eq!(since(&mut lamp), []);
    Ok(())
}

const SERVICES: &[&str] = &[
    "alarm_control_panel.alarm_arm_away",
    "alarm_control_panel.alarm_arm_custom_bypass",
    "alarm_control_panel.alarm_arm_home",
    "alarm_control_panel.alarm_arm_night",
    "alarm_control_panel.alarm_arm_vacation",
    "alarm_control_panel.alarm_disarm",
    "alarm_control_panel.alarm_trigger",
    "automation.toggle",
    "automation.trigger",
    "automation.turn_off",
    "automation.turn_on",
    "button.press",
    "climate.set_fan_mode",
    "climate.set_humidity",
    "climate.set_hvac_mode",
    "climate.set_preset_mode",
    "climate.set_swing_horizontal_mode",
    "climate.set_swing_mode",
    "climate.set_temperature",
    "climate.toggle",
    "climate.turn_off",
    "climate.turn_on",
    "cover.close_cover",
    "cover.close_cover_tilt",
    "cover.open_cover",
    "cover.open_cover_tilt",
    "cover.set_cover_position",
    "cover.set_cover_tilt_position",
    "cover.stop_cover",
    "cover.stop_cover_tilt",
    "cover.toggle",
    "cover.toggle_cover_tilt",
    "date.set_value",
    "datetime.set_value",
    "fan.decrease_speed",
    "fan.increase_speed",
    "fan.oscillate",
    "fan.set_direction",
    "fan.set_percentage",
    "fan.set_preset_mode",
    "fan.toggle",
    "fan.turn_off",
    "fan.turn_on",
    "homeassistant.toggle",
    "homeassistant.turn_off",
    "homeassistant.turn_on",
    "humidifier.set_humidity",
    "humidifier.set_mode",
    "humidifier.toggle",
    "humidifier.turn_off",
    "humidifier.turn_on",
    "lawn_mower.dock",
    "lawn_mower.pause",
    "lawn_mower.start_mowing",
    "lawn_mower.stop",
    "light.toggle",
    "light.turn_off",
    "light.turn_on",
    "lock.lock",
    "lock.open",
    "lock.unlock",
    "media_player.clear_playlist",
    "media_player.join",
    "media_player.media_next_track",
    "media_player.media_pause",
    "media_player.media_play",
    "media_player.media_play_pause",
    "media_player.media_previous_track",
    "media_player.media_seek",
    "media_player.media_stop",
    "media_player.play_media",
    "media_player.repeat_set",
    "media_player.select_sound_mode",
    "media_player.select_source",
    "media_player.shuffle_set",
    "media_player.toggle",
    "media_player.turn_off",
    "media_player.turn_on",
    "media_player.unjoin",
    "media_player.volume_down",
    "media_player.volume_mute",
    "media_player.volume_set",
    "media_player.volume_up",
    "number.set_value",
    "scene.turn_on",
    "select.select_first",
    "select.select_last",
    "select.select_next",
    "select.select_option",
    "select.select_previous",
    "siren.toggle",
    "siren.turn_off",
    "siren.turn_on",
    "switch.toggle",
    "switch.turn_off",
    "switch.turn_on",
    "text.set_value",
    "time.set_value",
    "update.install",
    "vacuum.clean_spot",
    "vacuum.locate",
    "vacuum.pause",
    "vacuum.return_to_base",
    "vacuum.set_fan_speed",
    "vacuum.start",
    "vacuum.stop",
    "valve.close_valve",
    "valve.open_valve",
    "valve.set_valve_position",
    "valve.stop_valve",
    "valve.toggle",
    "water_heater.set_away_mode",
    "water_heater.set_operation_mode",
    "water_heater.set_temperature",
    "water_heater.turn_off",
    "water_heater.turn_on",
];

#[tokio::test]
async fn these_are_the_services_of_a_home() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let services = home.services().services();
    let mut names: Vec<String> = services
        .iter()
        .flat_map(|(domain, services)| services.keys().map(move |name| format!("{domain}.{name}")))
        .collect();
    names.sort();
    assert_eq!(names, SERVICES);
    Ok(())
}
