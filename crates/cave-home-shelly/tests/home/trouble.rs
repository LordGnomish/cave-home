// SPDX-License-Identifier: Apache-2.0
//! Devices that are slow, broken, locked, exchanged or without power.

use crate::modern::{Fault, Model, Modern};
use crate::relays::boiler;
use crate::support::{Changes, Hub, TestError, TestResult, call, impatient, quick, settings};
use cave_home_hub::{Attributes, NewEntity};
use cave_home_shelly::{Pace, Password, ShellyConfig, ShellyDevice, Trouble};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::task::JoinSet;

/// A home that does not wait long for `device`.
fn impatient_hub(devices: Vec<ShellyDevice>) -> Result<Hub, TestError> {
    Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(devices)?
    })
}

#[tokio::test]
async fn a_device_with_a_password_wants_to_hear_it() -> TestResult {
    let boiler = Modern::plug_in(boiler().locked("open sesame")).await?;
    let hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    hub.call("switch.turn_on", "switch.boiler", json!({}))
        .await?;
    hub.until_it_is("switch.boiler", "on").await?;
    // An hour later it wants to be asked again.
    boiler.with(Model::forgets);
    hub.call("switch.turn_off", "switch.boiler", json!({}))
        .await?;
    hub.until_it_is("switch.boiler", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_right_password_that_comes_too_late_is_no_wrong_one() -> TestResult {
    for (late, hurried) in [(1, 0), (0, 1), (1, 1)] {
        let mut model = boiler().locked("open sesame");
        (model.late, model.hurried) = (late, hurried);
        let boiler = Modern::plug_in(model).await?;
        let hub = Hub::set_up(ShellyConfig {
            pace: Pace {
                wrong_password: Duration::from_secs(600),
                ..impatient()
            },
            ..settings(vec![boiler.told()?])?
        })?;
        hub.until_it_is("switch.boiler", "off").await?;
        // The same when somebody switches it.
        boiler.with(|model| (model.late, model.hurried) = (late, hurried));
        hub.call("switch.turn_on", "switch.boiler", json!({}))
            .await?;
        assert_eq!(boiler.asked_for("Switch.Set").len(), 1);
        assert_eq!(hub.trouble(), None);
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_device_that_lets_nobody_in_is_left_alone_for_a_while() -> TestResult {
    let mut model = boiler().locked("open sesame");
    // Somebody else has tried wrong passwords.
    model.hurried = u32::MAX;
    let boiler = Modern::plug_in(model).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            wrong_password: Duration::from_millis(600),
            ..impatient()
        },
        ..settings(vec![boiler.told()?])?
    })?;
    hub.until_it_has_trouble(Trouble::Locked).await?;
    assert_eq!(hub.state("switch.boiler"), None);
    let lines = boiler.lines();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(boiler.lines(), lines, "each try may make it longer");
    boiler.with(|model| model.hurried = 0);
    hub.until_it_is("switch.boiler", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_wrong_password_is_not_tried_over_and_over() -> TestResult {
    let boiler = Modern::plug_in(boiler().locked("open sesame")).await?;
    let wrong = ShellyDevice {
        password: Some(Password::new("open barley")),
        ..boiler.told()?
    };
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            wrong_password: Duration::from_secs(600),
            ..impatient()
        },
        ..settings(vec![wrong])?
    })?;
    hub.until_it_has_trouble(Trouble::WrongPassword).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(boiler.lines(), 1);
    assert_eq!(boiler.asked_for("Shelly.GetConfig"), [] as [Value; 0]);
    assert_eq!(hub.state("switch.boiler"), None);
    hub.stop().await?;

    let nothing = ShellyDevice {
        password: None,
        ..boiler.told()?
    };
    let hub = impatient_hub(vec![nothing])?;
    hub.until_it_has_trouble(Trouble::NoPassword).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_call_does_not_hurry_a_wrong_password() -> TestResult {
    let mut relay = Modern::plug_in(boiler().locked("open sesame")).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            wrong_password: Duration::from_secs(600),
            ..impatient()
        },
        ..settings(vec![relay.told()?])?
    })?;
    hub.until_it_is("switch.boiler", "off").await?;
    // Somebody gives it another password while it is away.
    relay.unplug().await;
    hub.until_it_is("switch.boiler", "unavailable").await?;
    relay.with(|model| {
        model.password = Some("open barley".to_owned());
        let slow = Fault::Slow(Duration::from_millis(150));
        model.answers.insert("Shelly.GetConfig".to_owned(), slow)
    });
    let before = relay.asked_for("Shelly.GetDeviceInfo").len();
    relay.plug_in_again().await?;
    // Something calls by its name while the password is tried.
    relay.is_asked("Shelly.GetDeviceInfo", before + 1).await?;
    let caller = Modern::plug_in(boiler()).await?;
    let a_while = async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        Ok(())
    };
    assert!(caller.wakes_up(hub.visitors()?, a_while).await.is_err());
    hub.until_it_has_trouble(Trouble::WrongPassword).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let tries = relay.asked_for("Shelly.GetDeviceInfo").len() - before;
    assert_eq!(tries, 1, "it is not tried before its time");
    hub.stop().await
}

#[tokio::test]
async fn a_password_that_somebody_changes_ends_the_talk() -> TestResult {
    let boiler = Modern::plug_in(boiler().locked("open sesame")).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            // Whoever wants something is the first to hear it.
            look: Duration::from_secs(600),
            ..impatient()
        },
        ..settings(vec![boiler.told()?])?
    })?;
    hub.until_it_is("switch.boiler", "off").await?;
    boiler.with(|model| {
        model.password = Some("another one".to_owned());
        model.forgets();
    });
    // One is on its way, and one waits.
    let slow = Fault::Slow(Duration::from_millis(200));
    boiler.with(|model| model.answers.insert("Switch.Set".to_owned(), slow));
    let (one, other) = tokio::join!(
        hub.refused("switch.turn_on", "switch.boiler", json!({})),
        async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            hub.refused("switch.turn_off", "switch.boiler", json!({}))
                .await
        },
    );
    for why in [one?, other?] {
        assert!(why.contains("the password for it is not right"), "{why}");
    }
    hub.until_it_is("switch.boiler", "unavailable").await?;
    boiler.with(|model| model.password = Some("open sesame".to_owned()));
    hub.until_it_is("switch.boiler", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_takes_too_long_is_an_error_for_whoever_asks() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            look: Duration::from_secs(600),
            ..impatient()
        },
        ..settings(vec![boiler.told()?])?
    })?;
    hub.until_it_is("switch.boiler", "off").await?;
    boiler.with(|model| model.answers.insert("Switch.Set".to_owned(), Fault::Never));
    let started = std::time::Instant::now();
    let ask = |service: &str| {
        let data = json!({"entity_id": "switch.boiler"});
        call(hub.home.clone(), service.to_owned(), data)
    };
    let answers = tokio::join!(ask("switch.turn_on"), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        ask("switch.turn_off").await
    });
    for answer in <[_; 2]>::from(answers) {
        let why = answer.err().ok_or("it has worked")?.to_string();
        assert!(
            why.contains("it does not answer — check that it has power"),
            "{why}"
        );
    }
    // Not each of them after the other.
    assert!(started.elapsed() < Duration::from_secs(5));
    boiler.with(|model| model.answers.clear());
    hub.until_it_is("switch.boiler", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_restart_of_the_device_is_no_trouble() -> TestResult {
    let mut boiler = Modern::plug_in(boiler()).await?;
    let hub = impatient_hub(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    boiler.unplug().await;
    hub.until_it_is("switch.boiler", "unavailable").await?;
    boiler.with(|model| {
        model.info["ver"] = json!("1.5.0");
        model.status["switch:0"]["output"] = json!(true);
    });
    boiler.plug_in_again().await?;
    hub.until_it_is("switch.boiler", "on").await?;
    let version = hub.attribute("update.boiler_update", "installed_version");
    assert_eq!(version, json!("1.5.0"));
    assert_eq!(hub.trouble(), None);
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_is_there_and_says_nothing_is_gone() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = impatient_hub(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    boiler.with(|model| {
        for name in ["Shelly.GetStatus", "GET /shelly"] {
            model.answers.insert(name.to_owned(), Fault::Never);
        }
    });
    hub.until_it_is("switch.boiler", "unavailable").await?;
    boiler.with(|model| model.answers.clear());
    hub.until_it_is("switch.boiler", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn answers_that_are_none_are_survived() -> TestResult {
    let long = json!({"id": 3, "result": "x".repeat(300_000)}).to_string();
    for (method, fault) in [
        ("GET /shelly", Fault::Raw("<html>printer</html>".to_owned())),
        (
            "GET /shelly",
            Fault::Raw(format!("{{\"a\": \"{}\"}}", "x".repeat(300_000))),
        ),
        (
            "Shelly.GetDeviceInfo",
            Fault::Raw(r#"{"id": 1, "result": {}}"#.to_owned()),
        ),
        (
            "Shelly.GetConfig",
            Fault::Raw(r#"{"id": 2, "result": [1, 2]}"#.to_owned()),
        ),
        ("Shelly.GetStatus", Fault::Raw(long)),
        (
            "Shelly.GetStatus",
            Fault::Raw(r#"{"id": 3, "result": {"sys": 5}}"#.to_owned()),
        ),
        ("Shelly.GetStatus", Fault::Error(-1, "no")),
        ("Shelly.GetConfig", Fault::HangUp),
    ] {
        let boiler = Modern::plug_in(boiler()).await?;
        boiler.with(|model| model.answers.insert(method.to_owned(), fault));
        let hub = impatient_hub(vec![boiler.told()?])?;
        hub.until_there_is_trouble().await?;
        assert_eq!(hub.shown(), []);
        boiler.with(|model| model.answers.clear());
        hub.until_it_is("switch.boiler", "off").await?;
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn strange_words_in_between_change_nothing() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    let other = json!({"switch:0": {"output": true}});
    let mut states = Changes::of(&hub.home);
    for frame in [
        json!("hello"),
        json!({"id": 99, "src": "x", "result": {}}),
        json!({"src": "shellyplus1pm-0000", "method": "NotifyStatus", "params": other}),
        json!({"method": "NotifyStatus", "params": [1]}),
        json!({"method": "NotifyStatus", "params": {"switch:0": 7}}),
        json!({"method": "NotifyStatus", "params": {"switch:x": {"output": true}}}),
        json!({"method": "NotifyEvent", "params": {"events": [1, {"event": "single_push"}]}}),
        json!({"method": "NotifyEvent", "params": {"events": {}}}),
        json!({"method": "Something", "params": {}}),
    ] {
        boiler.tells(frame);
    }
    boiler.changes("switch:0", json!({"id": 0, "output": false, "apower": 3.0}));
    hub.until_it_is("sensor.boiler_power", "3.0").await?;
    let states = states.so_far("switch.boiler");
    assert!(states.is_empty(), "{states:?}");
    assert_eq!(hub.state("switch.boiler").as_deref(), Some("off"));
    hub.stop().await
}

#[tokio::test]
async fn another_device_at_the_address_is_another_device() -> TestResult {
    let mut boiler = Modern::plug_in(boiler()).await?;
    let hub = impatient_hub(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    boiler.unplug().await;
    let new = Model::new("shellyplus1", "SNSW-001X16EU", "00005E0053EE")
        .called("Fountain")
        .having("switch:0", json!({"name": null}), json!({"output": true}));
    boiler.with(|model| *model = new);
    boiler.plug_in_again().await?;
    hub.until_it_is("switch.fountain", "on").await?;
    assert_eq!(hub.state("switch.boiler").as_deref(), Some("unavailable"));
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_was_not_meant_stays_out() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = impatient_hub(vec![ShellyDevice {
        mac: Some("00005E0053EE".to_owned()),
        ..boiler.told()?
    }])?;
    hub.until_it_has_trouble(Trouble::OtherDevice).await?;
    assert_eq!(hub.shown(), []);
    hub.stop().await
}

#[tokio::test]
async fn software_that_is_too_old_is_named() -> TestResult {
    let mut model = boiler();
    model.info["ver"] = json!("0.14.1");
    let boiler = Modern::plug_in(model).await?;
    let hub = impatient_hub(vec![boiler.told()?])?;
    hub.until_it_has_trouble(Trouble::TooOld).await?;
    boiler.with(|model| model.info["ver"] = json!("1.4.4"));
    hub.until_it_is("switch.boiler", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn one_device_with_two_addresses_is_there_once() -> TestResult {
    let mut one = Modern::plug_in(boiler()).await?;
    let other = Modern::plug_in(boiler()).await?;
    let hub = impatient_hub(vec![one.told()?, other.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    assert_eq!(hub.home.devices().list().len(), 1);
    let is_twice = |hub: &Hub| {
        let devices = hub.adapter.as_ref().map(cave_home_shelly::Shelly::devices);
        devices
            .into_iter()
            .flatten()
            .any(|device| device.trouble == Some(Trouble::Twice))
    };
    while !is_twice(&hub) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Whichever is left has it then.
    one.unplug().await;
    other.changes("switch:0", json!({"output": true}));
    hub.until_it_is("switch.boiler", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn twenty_plugs_lose_their_power_together() -> TestResult {
    let mut plugs = Vec::new();
    for number in 0..20 {
        let mac = format!("00005E0053{number:02}");
        let model = Model::new("shellyplusplugs", "SNPL-00112EU", &mac)
            .called(&format!("Plug {number}"))
            .having(
                "switch:0",
                json!({"name": null}),
                json!({"output": true, "apower": 5.0}),
            );
        plugs.push(Modern::plug_in(model).await?);
    }
    let devices: Result<Vec<_>, _> = plugs.iter().map(Modern::told).collect();
    let hub = impatient_hub(devices?)?;
    let all_are = |state: &'static str| {
        move |hub: &Hub| {
            (0..20)
                .all(|number| hub.state(&format!("switch.plug_{number}")).as_deref() == Some(state))
        }
    };
    hub.until("all plugs are there", all_are("on")).await?;
    for plug in &mut plugs {
        plug.unplug().await;
    }
    hub.until("all plugs are gone", all_are("unavailable"))
        .await?;
    // Whoever wants something hears at once that nobody is there.
    let mut calls = JoinSet::new();
    for number in 0..20 {
        let data = json!({"entity_id": format!("switch.plug_{number}")});
        calls.spawn(call(hub.home.clone(), "switch.turn_off".to_owned(), data));
    }
    while let Some(answer) = calls.join_next().await {
        // They are not available, so nobody is asked.
        answer??;
    }
    for plug in &mut plugs {
        plug.with(|model| model.status["switch:0"]["output"] = json!(false));
        plug.plug_in_again().await?;
    }
    hub.until("all plugs are back", all_are("off")).await?;
    hub.stop().await
}

#[tokio::test]
async fn it_ends_in_every_order() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let mut hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    hub.stop_adapter().await?;
    assert_eq!(hub.state("switch.boiler").as_deref(), Some("unavailable"));
    hub.stop().await?;

    // The home first.
    let mut hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    hub.home.stop().await?;
    boiler.changes("switch:0", json!({"output": true}));
    hub.stop_adapter().await?;

    // Before anybody has answered.
    let mut hub = Hub::with(vec![
        "192.0.2.1".parse::<cave_home_shelly::Address>()?.into(),
    ])?;
    hub.stop_adapter().await?;
    hub.stop().await
}

#[tokio::test]
async fn a_line_that_breaks_once_is_mended_at_once() -> TestResult {
    // More than the hub listens to: it hangs up.
    let too_much = || json!("x".repeat(300_000));
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    // It has been there for longer than the longest pause.
    tokio::time::sleep(quick().longest_pause * 2).await;
    let mut states = Changes::of(&hub.home);
    boiler.tells(too_much());
    boiler.is_asked("Shelly.GetStatus", 2).await?;
    boiler.changes("switch:0", json!({"output": true}));
    hub.until_it_is("switch.boiler", "on").await?;
    assert_eq!(boiler.lines(), 2);
    let states = states.so_far("switch.boiler");
    let states: Vec<_> = states.iter().map(|state| &state["state"]).collect();
    assert_eq!(states, ["on"]);
    hub.stop().await?;

    // One whose line breaks over and over is not there.
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            longest_pause: Duration::from_secs(600),
            ..quick()
        },
        ..settings(vec![boiler.told()?])?
    })?;
    hub.until_it_is("switch.boiler", "on").await?;
    boiler.tells(too_much());
    hub.until_it_is("switch.boiler", "unavailable").await?;
    hub.until_it_is("switch.boiler", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn an_answer_to_something_else_is_none() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = impatient_hub(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    boiler.with(|model| model.answers.insert("Switch.Set".to_owned(), Fault::Never));
    let (why, asked) = tokio::join!(
        hub.refused("switch.turn_on", "switch.boiler", json!({})),
        async {
            boiler.is_asked("Switch.Set", 1).await?;
            boiler.tells(json!({"id": 9999, "result": {"was_on": false}}));
            TestResult::Ok(())
        },
    );
    asked?;
    let why = why?;
    assert!(why.contains("it does not answer"), "{why}");
    hub.stop().await
}

#[tokio::test]
async fn an_entity_that_somebody_removes_takes_nothing_with_it() -> TestResult {
    let mut boiler = Modern::plug_in(boiler()).await?;
    let hub = impatient_hub(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    hub.home.remove_entity("binary_sensor.boiler_input_0")?;
    hub.home.remove_entity("sensor.boiler_power")?;
    boiler.changes("switch:0", json!({"output": true, "apower": 9.0}));
    hub.until_it_is("switch.boiler", "on").await?;
    boiler.unplug().await;
    hub.until_it_is("switch.boiler", "unavailable").await?;
    hub.until_it_is("sensor.boiler_voltage", "unavailable")
        .await?;
    boiler.plug_in_again().await?;
    hub.until_it_is("switch.boiler", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_button_that_somebody_removes_can_be_pressed() -> TestResult {
    let model = boiler().having(
        "input:5",
        json!({"name": "Bell", "type": "button"}),
        json!({"state": null}),
    );
    let boiler = Modern::plug_in(model).await?;
    let hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("event.boiler_bell", "unknown").await?;
    hub.home.remove_entity("event.boiler_bell")?;
    boiler.press(5, "single_push");
    boiler.changes("switch:0", json!({"output": true}));
    hub.until_it_is("switch.boiler", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn an_error_that_is_over_is_not_shown_any_more() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = impatient_hub(vec![boiler.told()?])?;
    let hot = "binary_sensor.boiler_overheating";
    hub.until_it_is(hot, "off").await?;
    boiler.changes("switch:0", json!({"errors": ["overtemp"]}));
    hub.until_it_is(hot, "on").await?;
    // It is named only while there is one.
    boiler.with(|model| {
        let relay = model.status["switch:0"].as_object_mut();
        relay.and_then(|relay| relay.remove("errors"))
    });
    hub.until_it_is(hot, "off").await?;
    hub.stop().await
}

/// Its id is free then, and something else may have it.
#[tokio::test]
async fn it_writes_nothing_to_what_has_its_id_now() -> TestResult {
    let mut boiler = Modern::plug_in(boiler()).await?;
    let hub = impatient_hub(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    let id = "sensor.boiler_power";
    hub.home.remove_entity(id)?;
    let other = NewEntity {
        platform: "example".to_owned(),
        unique_id: "another meter".to_owned(),
        domain: "sensor".to_owned(),
        name: "Boiler Power".to_owned(),
        device: None,
    };
    let other = hub.home.add(other, None)?;
    assert_eq!(other.id().as_deref(), Some(id));
    other.report("example", Attributes::new())?;
    boiler.changes("switch:0", json!({"output": true, "apower": 9.0}));
    hub.until_it_is("switch.boiler", "on").await?;
    assert_eq!(hub.state(id).as_deref(), Some("example"));
    boiler.unplug().await;
    hub.until_it_is("switch.boiler", "unavailable").await?;
    assert_eq!(hub.state(id).as_deref(), Some("example"));
    boiler.plug_in_again().await?;
    hub.until_it_is("switch.boiler", "on").await?;
    assert_eq!(hub.state(id).as_deref(), Some("example"));
    hub.stop().await
}

#[tokio::test]
async fn it_comes_back_with_a_new_name_and_its_state() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    let hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    hub.home.remove_entity("switch.boiler")?;
    boiler.is_set_up(|model| model.config["sys"]["device"]["name"] = json!("Kettle"));
    hub.until_it_is("switch.kettle", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_valve_without_settings_is_no_reason_to_stop() -> TestResult {
    let boiler = Modern::plug_in(boiler()).await?;
    boiler.with(|model| {
        model.config["blutrv:200"] = json!("x");
        model.status["blutrv:200"] = json!({"id": 200, "pos": 5});
    });
    let hub = Hub::with(vec![boiler.told()?])?;
    hub.until_it_is("switch.boiler", "off").await?;
    boiler.changes("switch:0", json!({"output": true}));
    hub.until_it_is("switch.boiler", "on").await?;
    hub.stop().await
}
