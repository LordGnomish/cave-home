// SPDX-License-Identifier: Apache-2.0
//! Automations: what the home does by itself when something changes.

use crate::support::{Scratch, TestResult, attributes, entity, has_run, notes, within};
use cave_home_hub::command::TurnOn;
use cave_home_hub::{Attributes, AutomationConfig, Command, Context, Event, Home, Refused};
use serde_json::{Value, json};
use std::num::NonZeroU8;
use std::sync::Arc;
use tokio::sync::mpsc::unbounded_channel;

/// Switch on, as the device likes.
const ON: Command = Command::ON;

/// When the entity `watched` becomes `on`, the home calls `service` of `light`
/// with `data`.
fn rule(
    id: &str,
    watched: &str,
    service: &str,
    data: &Value,
) -> Result<AutomationConfig, serde_json::Error> {
    serde_json::from_value(json!({
        "id": id,
        "triggers": [{ "platform": "state", "entity_id": watched, "to": "on" }],
        "actions": [{ "action": "service", "domain": "light", "service": service, "data": data }],
    }))
}

/// Have `entity_id` go off and on: once more somebody passes the sensor.
fn pass(home: &Home, entity_id: &str) -> Result<(), Refused> {
    home.report(entity_id, "off", Attributes::new())?;
    home.report(entity_id, "on", Attributes::new())
}

#[tokio::test]
async fn a_lamp_goes_on_when_somebody_passes_the_sensor() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let motion = home.add_entity(entity("binary_sensor", "1", "Motion"), None)?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "2", "Lamp"), control)?;
    let data = json!({ "entity_id": lamp, "brightness": 128 });
    home.automations()
        .add(rule("hall", &motion, "turn_on", &data)?)?;

    home.report(&motion, "off", Attributes::new())?;
    home.report(&motion, "on", Attributes::new())?;
    let expected = Command::TurnOn(TurnOn {
        brightness: NonZeroU8::new(128),
        ..TurnOn::default()
    });
    assert_eq!(within(asked.recv()).await?, Some(expected));
    // The lamp has not said anything yet.
    assert!(home.states().is_state(&lamp, "unknown"));
    home.report(&lamp, "on", attributes([("brightness", json!(128))]))?;
    assert!(home.states().is_state(&lamp, "on"));

    // Nothing but that has happened: not when the sensor went off, nor when
    // the lamp went on.
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

/// Milestone M1 (ROADMAP.md): "an automation can toggle it from a state-change
/// event". Nobody holds the automation but the home.
#[tokio::test]
async fn a_button_toggles_a_lamp_for_as_long_as_the_home_runs() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let button = home.add_entity(entity("binary_sensor", "1", "Button"), None)?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "2", "Lamp"), control)?;
    home.report(&lamp, "off", Attributes::new())?;
    let data = json!({ "entity_id": lamp });
    home.automations()
        .add(rule("button", &button, "toggle", &data)?)?;

    let on_and_off = [(ON, "on"), (Command::OFF, "off")];
    for (times, (expected, state)) in (1..=40).zip(on_and_off.into_iter().cycle()) {
        pass(&home, &button)?;
        assert_eq!(within(asked.recv()).await?, Some(expected));
        // The lamp does it and says so.
        home.report(&lamp, state, Attributes::new())?;
        has_run(&home, "button", times).await?;
    }
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

#[tokio::test]
async fn an_automation_with_the_id_of_another_takes_its_place() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let motion = home.add_entity(entity("binary_sensor", "1", "Motion"), None)?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "2", "Lamp"), control)?;
    let data = json!({ "entity_id": lamp });
    home.automations()
        .add(rule("hall", &motion, "turn_on", &data)?)?;
    home.automations()
        .add(rule("hall", &motion, "turn_off", &data)?)?;
    assert_eq!(home.automations().list().len(), 1);
    for times in 1..=3 {
        pass(&home, &motion)?;
        assert_eq!(within(asked.recv()).await?, Some(Command::OFF));
        has_run(&home, "hall", times).await?;
    }
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

#[tokio::test]
async fn an_automation_that_is_removed_or_switched_off_does_nothing() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let motion = home.add_entity(entity("binary_sensor", "1", "Motion"), None)?;
    let (control, mut asked) = notes();
    home.add_entity(entity("light", "2", "Lamp"), control)?;
    // Each of them asks for a brightness of its own.
    let bright = |brightness: u8| json!({ "entity_id": "light.lamp", "brightness": brightness });
    let automations = home.automations();
    for (id, brightness) in [("a", 1), ("b", 2), ("c", 3)] {
        automations.add(rule(id, &motion, "turn_on", &bright(brightness))?)?;
    }
    let ids = || -> Vec<String> {
        let list = home.automations().list();
        list.into_iter()
            .map(|automation| automation.config.id)
            .collect()
    };
    assert_eq!(ids(), ["a", "b", "c"]);

    assert!(automations.remove("a"));
    assert!(!automations.remove("a"));
    assert_eq!(ids(), ["b", "c"]);
    assert!(automations.get("a").is_none());
    assert!(!automations.set_enabled("a", true));
    assert!(automations.set_enabled("b", false));
    assert_eq!(
        automations.get("b").map(|automation| automation.enabled),
        Some(false)
    );

    pass(&home, &motion)?;
    let only = |brightness| {
        Some(Command::TurnOn(TurnOn {
            brightness: NonZeroU8::new(brightness),
            ..TurnOn::default()
        }))
    };
    assert_eq!(within(asked.recv()).await?, only(3));
    assert!(automations.set_enabled("b", true));
    assert!(automations.remove("c"));
    pass(&home, &motion)?;
    assert_eq!(within(asked.recv()).await?, only(2));
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

/// Both messages of a short press arrive together, and the first step of the
/// rule waits for the second one.
#[tokio::test]
async fn a_short_press_is_not_missed() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let button = home.add_entity(entity("binary_sensor", "1", "Button"), None)?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "2", "Lamp"), control)?;
    let mut config = rule("press", &button, "toggle", &json!({ "entity_id": lamp }))?;
    let let_go = json!({
        "action": "wait_for_trigger",
        "trigger": { "platform": "state", "entity_id": button, "to": "off" },
        "timeout_ms": 500,
    });
    config.actions.insert(0, serde_json::from_value(let_go)?);
    home.automations().add(config)?;
    for times in 1..=50 {
        home.report(&button, "on", Attributes::new())?;
        home.report(&button, "off", Attributes::new())?;
        assert_eq!(within(asked.recv()).await?, Some(ON));
        has_run(&home, "press", times).await?;
    }
    Ok(())
}

/// Whoever listens to the bus hears that a rule begins, by its name and by the
/// id Home Assistant would give it, so that a rule from there finds the one
/// it follows.
#[tokio::test]
async fn a_rule_that_begins_is_heard() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let motion = home.add_entity(entity("binary_sensor", "1", "Motion"), None)?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "2", "Lamp"), control)?;
    for (id, alias) in [
        ("1", Some("Akşam ışığı")),
        ("Hall 2", None),
        ("3", Some("…")),
    ] {
        let mut config = rule(id, &motion, "turn_on", &json!({ "entity_id": lamp }))?;
        config.alias = alias.map(str::to_owned);
        home.automations().add(config)?;
    }
    let (tell, mut heard) = unbounded_channel();
    let _listening = home.bus().async_listen_dyn(
        "automation_triggered",
        Arc::new(move |event: &Event| {
            let _ = tell.send(event.data.clone());
        }),
    );
    pass(&home, &motion)?;
    for (id, name, entity_id) in [
        ("1", "Akşam ışığı", "automation.aksam_isigi"),
        ("Hall 2", "Hall 2", "automation.hall_2"),
        ("3", "…", "automation.automation_3"),
    ] {
        let expected = json!({
            "name": name, "entity_id": entity_id, "item_id": id,
            "source": format!("state of {motion}"),
        });
        assert_eq!(within(heard.recv()).await?, Some(expected));
        assert_eq!(within(asked.recv()).await?, Some(ON));
    }
    Ok(())
}

/// Nothing in the home tells the engine that the home starts or stops: such a
/// rule would wait for ever without a word.
#[test]
fn an_automation_that_nothing_would_start_is_refused() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    for event in ["start", "shutdown"] {
        let trigger = json!({ "platform": "homeassistant", "event": event });
        let mut config = rule("morning", "binary_sensor.motion", "turn_on", &json!({}))?;
        // Also when the others are possible.
        config.triggers.push(serde_json::from_value(trigger)?);
        let refused = home.automations().add(config);
        assert_eq!(refused, Err(Refused::Trigger("homeassistant")));
        assert_eq!(home.automations().list().len(), 0);
    }
    Ok(())
}

/// The tasks of an automation run in the home, wherever the change comes from.
#[tokio::test]
async fn whoever_reports_needs_no_runtime() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let motion = home.add_entity(entity("binary_sensor", "1", "Motion"), None)?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "2", "Lamp"), control)?;
    let data = json!({ "entity_id": lamp });
    home.automations()
        .add(rule("hall", &motion, "turn_on", &data)?)?;
    let sensor = home.clone();
    let reported =
        std::thread::spawn(move || sensor.report("binary_sensor.motion", "on", Attributes::new()));
    reported
        .join()
        .map_err(|_| "the thread of the sensor ended")??;
    assert_eq!(within(asked.recv()).await?, Some(ON));
    Ok(())
}

/// What a part of the program tells the others on the bus starts automations
/// too.
#[tokio::test]
async fn an_event_starts_an_automation() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "2", "Lamp"), control)?;
    let mut config = rule("bell", "", "turn_on", &json!({ "entity_id": lamp }))?;
    config.triggers = vec![serde_json::from_value(json!({
        "platform": "event", "event_type": "doorbell", "event_data": { "button": 1 },
    }))?];
    home.automations().add(config)?;
    for button in [2, 1] {
        let data = json!({ "button": button });
        home.bus().fire(Event::new(
            "doorbell".to_owned(),
            data,
            cave_home_hub::EventOrigin::Local,
            Context::new(),
        ));
    }
    assert_eq!(within(asked.recv()).await?, Some(ON));
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

/// A script or a template that somebody else runs looks at this home and asks
/// its services.
#[tokio::test]
async fn a_script_can_run_in_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let (control, mut asked) = notes();
    let lamp = home.add_entity(entity("light", "1", "Lamp"), control)?;
    home.report(&lamp, "off", Attributes::new())?;

    let context = home.script_context();
    assert!(context.sm.is_state(&lamp, "off"));
    let data = json!({ "entity_id": lamp });
    let call = context
        .services
        .call("light", "turn_on", Some(data), None, false);
    call.await?;
    assert_eq!(within(asked.recv()).await?, Some(ON));
    home.stop().await?;
    Ok(())
}
