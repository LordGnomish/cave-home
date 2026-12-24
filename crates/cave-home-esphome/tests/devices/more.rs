// SPDX-License-Identifier: Apache-2.0
//! Valves, texts, dates and times, updates, water heaters, alarms and media
//! players: how they are, and what they are told.

use crate::node::{Node, Setup};
use crate::support::{Hub, Scratch, TestError, TestResult, at};
use cave_home_esphome::messages::*;
use serde_json::{Value, json};
use std::fmt::Debug;

/// A home with a device that has this `thing` and says this `state`.
async fn started(
    scratch: &Scratch,
    thing: &impl Numbered,
    state: &impl Numbered,
) -> Result<(Hub, Node), TestError> {
    let setup = Setup::new("house", "House", "00:00:5E:00:53:2C");
    let node = setup.with(thing).being(state).plug_in().await?;
    let hub = Hub::start(scratch, vec![at(&node)])?;
    node.is_heard().await?;
    Ok((hub, node))
}

#[tokio::test]
async fn a_valve() -> TestResult {
    let scratch = Scratch::new()?;
    let valve = ListEntitiesValveResponse {
        key: 1,
        name: "Water".into(),
        device_class: "water".into(),
        supports_position: true,
        supports_stop: true,
        ..ListEntitiesValveResponse::default()
    };
    let is = |position, current_operation| ValveStateResponse {
        key: 1,
        position,
        current_operation,
        device_id: 0,
    };
    let (hub, node) = started(&scratch, &valve, &is(0.0, 0)).await?;
    let id = "valve.house_water";
    hub.until_it_is(id, "closed").await?;
    let expected = json!({
        "current_position": 0, "is_closed": true, "device_class": "water",
        "supported_features": 15,
    });
    assert_eq!(hub.attributes(id), expected);
    for (state, expected) in [
        (is(0.4, 1), "opening"),
        (is(0.3, 2), "closing"),
        (is(0.3, 0), "open"),
    ] {
        node.says(&state);
        hub.until_it_is(id, expected).await?;
    }
    assert_eq!(hub.attributes(id)["current_position"], json!(30));
    hub.stop().await
}

#[tokio::test]
async fn a_text_that_can_be_set() -> TestResult {
    let scratch = Scratch::new()?;
    let text = ListEntitiesTextResponse {
        key: 1,
        name: "Greeting".into(),
        min_length: 1,
        max_length: 20,
        ..ListEntitiesTextResponse::default()
    };
    let hello = TextStateResponse {
        key: 1,
        state: "hello".into(),
        ..TextStateResponse::default()
    };
    let (hub, node) = started(&scratch, &text, &hello).await?;
    let id = "text.house_greeting";
    hub.until_it_is(id, "hello").await?;
    let expected = json!({ "min": 1, "max": 20, "mode": "text", "pattern": "" });
    assert_eq!(hub.attributes(id), expected);
    let unique_id = hub.home.entities().get(id).map(|entity| entity.unique_id);
    // Home Assistant has always called the kind like that.
    let expected = "00:00:5E:00:53:2C-text_info-greeting";
    assert_eq!(unique_id.as_deref(), Some(expected));
    node.says(&TextStateResponse {
        missing_state: true,
        ..hello
    });
    hub.until_it_is(id, "unknown").await?;
    hub.stop().await
}

#[tokio::test]
async fn days_and_times() -> TestResult {
    let scratch = Scratch::new()?;
    let day = ListEntitiesDateResponse {
        key: 1,
        name: "Day".into(),
        ..Default::default()
    };
    let is = DateStateResponse {
        key: 1,
        year: 2026,
        month: 2,
        day: 28,
        ..Default::default()
    };
    let (hub, node) = started(&scratch, &day, &is).await?;
    hub.until_it_is("date.house_day", "2026-02-28").await?;
    node.says(&DateStateResponse { day: 30, ..is });
    hub.until_it_is("date.house_day", "unknown").await?;
    hub.stop().await?;

    let scratch = Scratch::new()?;
    let wake = ListEntitiesTimeResponse {
        key: 1,
        name: "Wake".into(),
        ..Default::default()
    };
    let is = TimeStateResponse {
        key: 1,
        hour: 6,
        minute: 5,
        second: 0,
        ..Default::default()
    };
    let (hub, node) = started(&scratch, &wake, &is).await?;
    hub.until_it_is("time.house_wake", "06:05:00").await?;
    node.says(&TimeStateResponse {
        missing_state: true,
        ..is
    });
    hub.until_it_is("time.house_wake", "unknown").await?;
    hub.stop().await?;

    let scratch = Scratch::new()?;
    let start = ListEntitiesDateTimeResponse {
        key: 1,
        name: "Start".into(),
        ..Default::default()
    };
    let is = DateTimeStateResponse {
        key: 1,
        epoch_seconds: 1024,
        ..Default::default()
    };
    let (hub, node) = started(&scratch, &start, &is).await?;
    hub.until_it_is("datetime.house_start", "1970-01-01T00:17:04+00:00")
        .await?;
    node.says(&DateTimeStateResponse {
        missing_state: true,
        ..is
    });
    hub.until_it_is("datetime.house_start", "unknown").await?;
    hub.stop().await
}

/// Somebody rings twice. The state is when that was, also after the device has
/// been away.
#[tokio::test]
async fn a_bell_rings() -> TestResult {
    let scratch = Scratch::new()?;
    let bell = ListEntitiesEventResponse {
        key: 1,
        name: "Bell".into(),
        device_class: "doorbell".into(),
        event_types: vec!["press".into(), "hold".into()],
        ..ListEntitiesEventResponse::default()
    };
    let setup = Setup::new("house", "House", "00:00:5E:00:53:2C").with(&bell);
    let node = setup.plug_in().await?;
    let hub = Hub::start(&scratch, vec![at(&node)])?;
    node.is_heard().await?;
    let id = "event.house_bell";
    hub.until_it_is(id, "unknown").await?;
    let mut last = "unknown".to_owned();
    for event_type in ["press", "press", "hold"] {
        // Two of them within a millisecond are one.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        node.says(&EventResponse {
            key: 1,
            event_type: event_type.into(),
            device_id: 0,
        });
        hub.until("the bell", |hub| {
            hub.state(id).is_some_and(|state| state != last)
        })
        .await?;
        last = hub.state(id).ok_or("no state")?;
        assert!(last.starts_with("20") && last.ends_with("+00:00"), "{last}");
        let expected = json!({
            "device_class": "doorbell", "event_type": event_type,
            "event_types": ["press", "hold"],
        });
        assert_eq!(hub.attributes(id), expected);
    }
    // Somebody rings and rings. Each time counts for the rules.
    let mut changes = 0;
    let (count, mut counted) = tokio::sync::mpsc::unbounded_channel();
    let ring = move |_: &cave_home_hub::Event| {
        let _ = count.send(());
    };
    let bus = hub.home.bus();
    let _listening = bus.async_listen_dyn("state_changed", std::sync::Arc::new(ring));
    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        node.says(&EventResponse {
            key: 1,
            event_type: "hold".into(),
            device_id: 0,
        });
    }
    while changes < 20 {
        crate::support::within("a ring", counted.recv()).await?;
        changes += 1;
    }
    last = hub.state(id).ok_or("no state")?;
    let (mut setup, address) = node.unplug().await?;
    // Such a device does not tell what was.
    setup.states.clear();
    hub.until_it_is(id, "unavailable").await?;
    let _node = setup.plug_in_at(address).await?;
    hub.until_it_is(id, &last).await?;
    assert_eq!(hub.attributes(id)["event_type"], json!("hold"));
    hub.stop().await
}

#[tokio::test]
async fn new_software_for_a_device() -> TestResult {
    let scratch = Scratch::new()?;
    let update = ListEntitiesUpdateResponse {
        key: 1,
        name: "Software".into(),
        device_class: "firmware".into(),
        ..ListEntitiesUpdateResponse::default()
    };
    let is = |current: &str, latest: &str| UpdateStateResponse {
        key: 1,
        current_version: current.into(),
        latest_version: latest.into(),
        title: "Example".into(),
        release_summary: "x".repeat(300),
        release_url: "https://example.com/news".into(),
        ..UpdateStateResponse::default()
    };
    let (hub, node) = started(&scratch, &update, &is("1.9.0", "1.10.0")).await?;
    let id = "update.house_software";
    hub.until_it_is(id, "on").await?;
    let expected = json!({
        "auto_update": false, "device_class": "firmware", "display_precision": 0,
        "in_progress": false, "installed_version": "1.9.0", "latest_version": "1.10.0",
        "release_summary": null, "release_url": "https://example.com/news",
        "skipped_version": null, "supported_features": 21, "title": "Example",
        "update_percentage": null,
    });
    assert_eq!(hub.attributes(id), expected);
    for (current, latest, expected) in [
        ("1.10.0", "1.10.0", "off"),
        ("1.10.0", "1.11", "on"),
        ("1.10.0", "1.9.9", "off"),
        ("1.10", "1.10.0", "off"),
        ("1.10", "v1.10", "off"),
        ("blue", "green", "on"),
        // The same version, made from other files.
        ("2025.11.5_c51f7548", "2025.11.5_d00dfeed", "off"),
        ("2025.11.5_c51f7548", "2025.12.0_a0000000", "on"),
    ] {
        node.says(&is(current, latest));
        let what = format!("{current} and {latest}");
        hub.until(&what, |hub| {
            hub.state(id).as_deref() == Some(expected)
                && hub.attributes(id)["latest_version"] == json!(latest)
        })
        .await?;
    }
    node.says(&UpdateStateResponse {
        in_progress: true,
        // It does not know how far it is.
        progress: 40.7,
        ..is("1", "2")
    });
    let is_there = |hub: &Hub| hub.attributes(id)["in_progress"] == json!(true);
    hub.until("the beginning", is_there).await?;
    assert_eq!(hub.attributes(id)["update_percentage"], json!(null));
    node.says(&UpdateStateResponse {
        in_progress: true,
        has_progress: true,
        progress: 40.7,
        ..is("1", "2")
    });
    let progress = |hub: &Hub| hub.attributes(id)["update_percentage"] == json!(40);
    hub.until("the progress", progress).await?;
    node.says(&UpdateStateResponse {
        missing_state: true,
        ..is("1", "2")
    });
    hub.until_it_is(id, "unknown").await?;
    hub.stop().await
}

#[tokio::test]
async fn hot_water() -> TestResult {
    let scratch = Scratch::new()?;
    let boiler = ListEntitiesWaterHeaterResponse {
        key: 1,
        name: "Boiler".into(),
        min_temperature: 30.0,
        max_temperature: 65.0,
        target_temperature_step: 0.5,
        supported_modes: vec![0, 1, 5],
        supported_features: 31,
        ..ListEntitiesWaterHeaterResponse::default()
    };
    let is = WaterHeaterStateResponse {
        key: 1,
        current_temperature: 48.25,
        target_temperature: 55.0,
        mode: 5,
        state: 3,
        ..WaterHeaterStateResponse::default()
    };
    let (hub, node) = started(&scratch, &boiler, &is).await?;
    let id = "water_heater.house_boiler";
    hub.until_it_is(id, "heat_pump").await?;
    let expected = json!({
        "away_mode": "on", "current_temperature": 48.2, "max_temp": 65.0, "min_temp": 30.0,
        "operation_list": ["off", "eco", "heat_pump"], "operation_mode": "heat_pump",
        "supported_features": 15, "target_temp_high": null, "target_temp_low": null,
        "target_temp_step": 0.5, "temperature": 55.0, "temperature_unit": "°C",
    });
    assert_eq!(hub.attributes(id), expected);
    node.says(&WaterHeaterStateResponse {
        mode: 0,
        // It is on, and nobody is away.
        state: 2,
        ..is
    });
    hub.until_it_is(id, "off").await?;
    assert_eq!(hub.attributes(id)["away_mode"], json!("off"));
    node.says(&WaterHeaterStateResponse {
        missing_state: true,
        ..is
    });
    hub.until_it_is(id, "unknown").await?;
    hub.stop().await
}

#[tokio::test]
async fn an_alarm() -> TestResult {
    let scratch = Scratch::new()?;
    let alarm = ListEntitiesAlarmControlPanelResponse {
        key: 1,
        name: "Alarm".into(),
        supported_features: 64 + 3,
        requires_code: true,
        ..ListEntitiesAlarmControlPanelResponse::default()
    };
    let is = |state| AlarmControlPanelStateResponse {
        key: 1,
        state,
        device_id: 0,
    };
    let (hub, node) = started(&scratch, &alarm, &is(0)).await?;
    let id = "alarm_control_panel.house_alarm";
    hub.until_it_is(id, "disarmed").await?;
    let expected = json!({
        "changed_by": null, "code_arm_required": false, "code_format": "number",
        "supported_features": 3,
    });
    assert_eq!(hub.attributes(id), expected);
    for (state, expected) in [
        (1, "armed_home"),
        (2, "armed_away"),
        (3, "armed_night"),
        (4, "armed_vacation"),
        (6, "pending"),
        (7, "arming"),
        (8, "disarming"),
        (9, "triggered"),
        (10, "unknown"),
    ] {
        node.says(&is(state));
        hub.until_it_is(id, expected).await?;
    }
    hub.stop().await
}

#[tokio::test]
async fn a_media_player() -> TestResult {
    let scratch = Scratch::new()?;
    let radio = ListEntitiesMediaPlayerResponse {
        key: 1,
        name: "Radio".into(),
        feature_flags: 12,
        ..ListEntitiesMediaPlayerResponse::default()
    };
    let is = |state| MediaPlayerStateResponse {
        key: 1,
        state,
        volume: 0.3,
        muted: false,
        device_id: 0,
    };
    let (hub, node) = started(&scratch, &radio, &is(2)).await?;
    let id = "media_player.house_radio";
    hub.until_it_is(id, "playing").await?;
    let expected = json!({
        "device_class": "speaker", "is_volume_muted": false, "supported_features": 12,
        "volume_level": 0.3,
    });
    assert_eq!(hub.attributes(id), expected);
    for (state, expected) in [
        (1, "idle"),
        (3, "paused"),
        (4, "playing"),
        (6, "on"),
        (0, "unknown"),
        (5, "off"),
    ] {
        node.says(&is(state));
        hub.until_it_is(id, expected).await?;
    }
    let expected = json!({ "device_class": "speaker", "supported_features": 12 });
    assert_eq!(hub.attributes(id), expected);
    hub.stop().await
}

/// What `thing` is told when the home calls `service` for it.
async fn told<M: Numbered>(
    thing: &impl Numbered,
    state: &impl Numbered,
    calls: Vec<(&str, Value)>,
) -> Result<Vec<M>, TestError> {
    let scratch = Scratch::new()?;
    let (hub, mut node) = started(&scratch, thing, state).await?;
    let id = hub.ids().pop().ok_or("nothing is there")?;
    hub.until("what the device says", |hub| {
        hub.state(&id).is_some_and(|state| state != "unknown")
    })
    .await?;
    let mut told = Vec::new();
    for (service, data) in calls {
        hub.call(service, &id, data).await?;
        told.push(node.is_told().await?);
    }
    assert_eq!(node.commands_left(), 0);
    hub.stop().await?;
    Ok(told)
}

/// `thing` is told what is `expected`, one for each call.
async fn are_told<M: Numbered + PartialEq + Debug>(
    thing: &impl Numbered,
    state: &impl Numbered,
    calls: Vec<(&str, Value)>,
    expected: &[M],
) -> TestResult {
    assert_eq!(told::<M>(thing, state, calls).await?, expected);
    Ok(())
}

#[tokio::test]
async fn a_valve_is_turned() -> TestResult {
    let valve = |supports_position| ListEntitiesValveResponse {
        key: 1,
        name: "Water".into(),
        supports_position,
        supports_stop: true,
        ..ListEntitiesValveResponse::default()
    };
    let is = ValveStateResponse {
        key: 1,
        position: 0.4,
        ..ValveStateResponse::default()
    };
    let to = |position| ValveCommandRequest {
        key: 1,
        has_position: true,
        position,
        ..ValveCommandRequest::default()
    };
    let calls = || {
        vec![
            ("valve.open_valve", json!({})),
            ("valve.close_valve", json!({})),
            ("valve.stop_valve", json!({})),
        ]
    };
    let stop = ValveCommandRequest {
        key: 1,
        stop: true,
        ..ValveCommandRequest::default()
    };
    let expected = [to(1.0), to(0.0), stop];
    are_told(&valve(false), &is, calls(), &expected).await?;
    are_told(&valve(true), &is, calls(), &expected).await?;
    let position = vec![("valve.set_valve_position", json!({ "position": 37 }))];
    are_told(&valve(true), &is, position, &[to(0.37)]).await?;
    Ok(())
}

/// A password is set like any other text, and the home shows it to nobody.
#[tokio::test]
async fn a_text_that_is_a_password() -> TestResult {
    let scratch = Scratch::new()?;
    let text = ListEntitiesTextResponse {
        key: 1,
        name: "Guest Wi-Fi".into(),
        max_length: 20,
        mode: 1,
        ..ListEntitiesTextResponse::default()
    };
    let is = |state: &str| TextStateResponse {
        key: 1,
        state: state.into(),
        ..TextStateResponse::default()
    };
    let (hub, mut node) = started(&scratch, &text, &is("open please")).await?;
    let id = "text.house_guest_wi_fi";
    // It is known when the attributes are there.
    hub.until("the attributes", |hub| {
        hub.attributes(id)["max"] == json!(20)
    })
    .await?;
    hub.call("text.set_value", id, json!({ "value": "open now" }))
        .await?;
    let expected = TextCommandRequest {
        key: 1,
        state: "open now".into(),
        device_id: 0,
    };
    assert_eq!(node.is_told::<TextCommandRequest>().await?, expected);
    node.says(&is("open now"));
    // Each message is behind the one before.
    hub.call("text.set_value", id, json!({ "value": "x" }))
        .await?;
    node.is_told::<TextCommandRequest>().await?;
    assert_eq!(hub.state(id).as_deref(), Some("unknown"));
    let expected = json!({ "min": 0, "max": 20, "mode": "password", "pattern": "" });
    assert_eq!(hub.attributes(id), expected);
    hub.stop().await
}

#[tokio::test]
async fn days_and_times_are_set() -> TestResult {
    let day = ListEntitiesDateResponse {
        key: 1,
        name: "Day".into(),
        ..Default::default()
    };
    let is = DateStateResponse {
        key: 1,
        year: 2026,
        month: 2,
        day: 28,
        ..Default::default()
    };
    let calls = vec![("date.set_value", json!({ "date": "2026-12-24" }))];
    let expected = DateCommandRequest {
        key: 1,
        year: 2026,
        month: 12,
        day: 24,
        device_id: 0,
    };
    are_told(&day, &is, calls, &[expected]).await?;

    let wake = ListEntitiesTimeResponse {
        key: 1,
        name: "Wake".into(),
        ..Default::default()
    };
    let is = TimeStateResponse {
        key: 1,
        hour: 6,
        ..Default::default()
    };
    let calls = vec![("time.set_value", json!({ "time": "07:30:15" }))];
    let expected = TimeCommandRequest {
        key: 1,
        hour: 7,
        minute: 30,
        second: 15,
        device_id: 0,
    };
    are_told(&wake, &is, calls, &[expected]).await?;

    let start = ListEntitiesDateTimeResponse {
        key: 1,
        name: "Start".into(),
        ..Default::default()
    };
    let is = DateTimeStateResponse {
        key: 1,
        epoch_seconds: 1024,
        ..Default::default()
    };
    let at = |moment: &str| ("datetime.set_value", json!({ "datetime": moment }));
    let expected = |epoch_seconds| DateTimeCommandRequest {
        key: 1,
        epoch_seconds,
        device_id: 0,
    };
    let calls = vec![
        at("1970-01-02T00:00:07+00:00"),
        at("1970-01-02T02:00:07+02:00"),
    ];
    let twice = [expected(86_407), expected(86_407)];
    are_told(&start, &is, calls, &twice).await?;
    for moment in ["1969-12-31T23:59:59+00:00", "2106-02-07T06:28:16+00:00"] {
        let call = told::<DateTimeCommandRequest>(&start, &is, vec![at(moment)]).await;
        let refused = call.err().ok_or("it is possible")?.to_string();
        assert!(refused.contains("cannot count to that date"), "{refused}");
    }
    Ok(())
}

#[tokio::test]
async fn new_software_is_installed() -> TestResult {
    let update = ListEntitiesUpdateResponse {
        key: 1,
        name: "Software".into(),
        ..ListEntitiesUpdateResponse::default()
    };
    let is = UpdateStateResponse {
        key: 1,
        current_version: "1".into(),
        latest_version: "2".into(),
        ..UpdateStateResponse::default()
    };
    let expected = UpdateCommandRequest {
        key: 1,
        command: 1,
        device_id: 0,
    };
    let calls = vec![("update.install", json!({}))];
    are_told(&update, &is, calls, &[expected]).await?;
    Ok(())
}

#[tokio::test]
async fn hot_water_is_set() -> TestResult {
    let boiler = ListEntitiesWaterHeaterResponse {
        key: 1,
        name: "Boiler".into(),
        min_temperature: 30.0,
        max_temperature: 65.0,
        supported_modes: vec![0, 1, 5],
        supported_features: 31,
        ..ListEntitiesWaterHeaterResponse::default()
    };
    let is = WaterHeaterStateResponse {
        key: 1,
        mode: 5,
        ..WaterHeaterStateResponse::default()
    };
    let expected = |has_fields, mode, target_temperature, state| WaterHeaterCommandRequest {
        key: 1,
        has_fields,
        mode,
        target_temperature,
        state,
        device_id: 0,
    };
    let set = "water_heater.set_temperature";
    let calls = vec![
        ("water_heater.turn_on", json!({})),
        ("water_heater.turn_off", json!({})),
        ("water_heater.set_away_mode", json!({ "away_mode": true })),
        ("water_heater.set_away_mode", json!({ "away_mode": false })),
        (
            "water_heater.set_operation_mode",
            json!({ "operation_mode": "heat_pump" }),
        ),
        (set, json!({ "temperature": 55.5 })),
        (set, json!({ "temperature": 50, "operation_mode": "eco" })),
    ];
    are_told(
        &boiler,
        &is,
        calls,
        &[
            expected(32, 0, 0.0, 2),
            expected(32, 0, 0.0, 0),
            expected(64, 0, 0.0, 1),
            expected(64, 0, 0.0, 0),
            expected(1, 5, 0.0, 0),
            expected(2, 0, 55.5, 0),
            expected(3, 1, 50.0, 0),
        ],
    )
    .await?;
    // One that counts in Kelvin.
    let boiler = ListEntitiesWaterHeaterResponse {
        min_temperature: 303.15,
        max_temperature: 338.15,
        temperature_unit: 2,
        ..boiler
    };
    let warm = vec![(set, json!({ "temperature": 55.5 }))];
    are_told(&boiler, &is, warm, &[expected(2, 0, 328.65, 0)]).await?;
    // The device knows it, and this one does not have it.
    let gas = vec![(set, json!({ "temperature": 50, "operation_mode": "gas" }))];
    let call = told::<WaterHeaterCommandRequest>(&boiler, &is, gas).await;
    let refused = call.err().ok_or("it is possible")?.to_string();
    assert!(
        refused.contains("has no `operation_mode` with the name `gas`"),
        "{refused}"
    );
    Ok(())
}

#[tokio::test]
async fn an_alarm_is_armed() -> TestResult {
    let alarm = ListEntitiesAlarmControlPanelResponse {
        key: 1,
        name: "Alarm".into(),
        supported_features: 63,
        requires_code: true,
        ..ListEntitiesAlarmControlPanelResponse::default()
    };
    let is = AlarmControlPanelStateResponse {
        key: 1,
        ..AlarmControlPanelStateResponse::default()
    };
    let words = [
        "disarm",
        "arm_away",
        "arm_home",
        "arm_night",
        "arm_vacation",
        "arm_custom_bypass",
        "trigger",
    ];
    let services = words.map(|word| format!("alarm_control_panel.alarm_{word}"));
    let calls = services
        .iter()
        .map(|service| (&**service, json!({ "code": "2580" })));
    let told = told::<AlarmControlPanelCommandRequest>(&alarm, &is, calls.collect()).await?;
    let commands: Vec<_> = told
        .iter()
        .map(|told| (told.command, &*told.code))
        .collect();
    assert_eq!(
        commands,
        [0, 1, 2, 3, 4, 5, 6].map(|command| (command, "2580"))
    );
    Ok(())
}

#[tokio::test]
async fn a_media_player_plays() -> TestResult {
    let radio = ListEntitiesMediaPlayerResponse {
        key: 1,
        name: "Radio".into(),
        // Everything there is.
        feature_flags: (1 << 23) - 1,
        ..ListEntitiesMediaPlayerResponse::default()
    };
    let is = MediaPlayerStateResponse {
        key: 1,
        state: 2,
        volume: 0.3,
        ..MediaPlayerStateResponse::default()
    };
    let mute = |mute: bool| json!({ "is_volume_muted": mute });
    let repeat = |repeat: &str| json!({ "repeat": repeat });
    let calls = vec![
        ("media_player.media_play", json!({})),
        ("media_player.media_pause", json!({})),
        ("media_player.media_stop", json!({})),
        ("media_player.volume_mute", mute(true)),
        ("media_player.volume_mute", mute(false)),
        ("media_player.volume_up", json!({})),
        ("media_player.volume_down", json!({})),
        ("media_player.repeat_set", repeat("one")),
        ("media_player.repeat_set", repeat("off")),
        ("media_player.clear_playlist", json!({})),
        ("media_player.turn_on", json!({})),
        ("media_player.turn_off", json!({})),
    ];
    let press = |command| MediaPlayerCommandRequest {
        key: 1,
        has_command: true,
        command,
        ..MediaPlayerCommandRequest::default()
    };
    let expected = [0, 1, 2, 3, 4, 6, 7, 9, 10, 11, 12, 13].map(press);
    are_told(&radio, &is, calls, &expected).await?;

    let play = |more: Value| {
        let mut data = json!({
            "media_content_id": "http://example.com/a.mp3", "media_content_type": "music",
        });
        for (name, value) in more.as_object().into_iter().flatten() {
            data[name] = value.clone();
        }
        ("media_player.play_media", data)
    };
    let calls = vec![
        ("media_player.volume_set", json!({ "volume_level": 0.5 })),
        play(json!({})),
        play(json!({ "announce": true })),
    ];
    let volume = MediaPlayerCommandRequest {
        key: 1,
        has_volume: true,
        volume: 0.5,
        ..MediaPlayerCommandRequest::default()
    };
    let song = MediaPlayerCommandRequest {
        key: 1,
        has_media_url: true,
        media_url: "http://example.com/a.mp3".into(),
        ..MediaPlayerCommandRequest::default()
    };
    let announced = MediaPlayerCommandRequest {
        has_announcement: true,
        announcement: true,
        ..song.clone()
    };
    are_told(&radio, &is, calls, &[volume, song, announced]).await?;
    for (call, why) in [
        (play(json!({ "enqueue": "next" })), "plays at once"),
        (play(json!({ "enqueue": "add" })), "plays at once"),
        (
            ("media_player.media_next_track", json!({})),
            "cannot do that",
        ),
        (("media_player.repeat_set", repeat("all")), "cannot do that"),
    ] {
        let call = told::<MediaPlayerCommandRequest>(&radio, &is, vec![call]).await;
        let refused = call.err().ok_or("it is possible")?.to_string();
        assert!(refused.contains(why), "{refused}");
    }
    Ok(())
}
