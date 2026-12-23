// SPDX-License-Identifier: Apache-2.0
//! Things that a home shows and cannot ask for anything yet.

use crate::node::{Node, Setup};
use crate::support::{Hub, Scratch, TestError, TestResult, at};
use cave_home_esphome::messages::*;
use serde_json::json;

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
        mode: 1,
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
    let expected = json!({ "min": 1, "max": 20, "mode": "password", "pattern": "" });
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
        "target_temp_step": 0.5, "temperature": 55.0,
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
