// SPDX-License-Identifier: Apache-2.0
//! Battery sensors of the second generation and later, which call the hub
//! when they wake up.

use crate::classic::{Classic, Fault as Broken};
use crate::modern::{Fault, Model, Modern};
use crate::support::{Hub, TestResult, impatient, settings, within};
use cave_home_shelly::{Pace, ShellyConfig};
use futures::SinkExt;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

pub fn bath() -> Model {
    let mut model = Model::new("shellyhtg3", "S3SN-0U12A", "00005E005371")
        .called("Bath")
        .having(
            "temperature:0",
            json!({"name": null}),
            json!({"tC": 21.4, "tF": 70.5}),
        )
        .having("humidity:0", json!({"name": null}), json!({"rh": 55.0}))
        .having(
            "devicepower:0",
            json!({}),
            json!({"battery": {"V": 5.6, "percent": 81}, "external": {"present": false}}),
        );
    model.status["sys"]["wakeup_period"] = json!(7200);
    model
}

#[tokio::test]
async fn a_sensor_finds_the_hub_by_itself() -> TestResult {
    let bath = Modern::plug_in(bath()).await?;
    let hub = Hub::with(Vec::new())?;
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_there).await?;
    for (id, state) in [
        ("sensor.bath_temperature", "21.4"),
        ("sensor.bath_battery", "81"),
        ("binary_sensor.bath_external_power", "off"),
        ("update.bath_update", "off"),
    ] {
        assert_eq!(hub.state(id).as_deref(), Some(state), "{id}");
    }
    // It sleeps, and is not gone.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(hub.state("sensor.bath_humidity").as_deref(), Some("55.0"));
    let entity = hub
        .home
        .entities()
        .get("sensor.bath_humidity")
        .ok_or("no sensor")?;
    assert_eq!(entity.unique_id, "00005E005371-humidity:0-humidity_rh");

    // The next time it only says how it is: every question costs it battery.
    let asked = bath.asked_for("Shelly.GetConfig").len();
    bath.with(|model| model.status["humidity:0"]["rh"] = json!(71.5));
    let is_damp = async { hub.until_it_is("sensor.bath_humidity", "71.5").await };
    bath.wakes_up(hub.visitors()?, is_damp).await?;
    assert_eq!(bath.asked_for("Shelly.GetConfig").len(), asked);

    // Somebody has given it another name in the meantime.
    bath.with(|model| {
        model.config["sys"]["device"]["name"] = json!("Laundry");
        model.config["sys"]["cfg_rev"] = json!(12);
        model.status["sys"]["cfg_rev"] = json!(12);
    });
    let has_name = async {
        hub.until("the sensor has its new name", |hub| {
            let state = hub.home.states().get("sensor.bath_humidity");
            state.is_some_and(|state| state.name() == "Laundry Humidity")
        })
        .await
    };
    bath.wakes_up(hub.visitors()?, has_name).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_does_not_come_any_more_is_gone_after_its_time() -> TestResult {
    let mut model = bath();
    model.status["sys"]["wakeup_period"] = json!(1);
    let bath = Modern::plug_in(model).await?;
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    hub.look_after(ShellyConfig {
        memory: Some(memory.clone()),
        ..settings(Vec::new())?
    })?;
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    let started = std::time::Instant::now();
    bath.wakes_up(hub.visitors()?, is_there).await?;
    // The file is written while everything runs: there may be no other time.
    let is_in_file = |is_so: bool| {
        let memory = &memory;
        within("the file", async move {
            loop {
                let text = std::fs::read_to_string(memory).unwrap_or_default();
                if !text.is_empty() && text.contains("humidity:0") == is_so {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    };
    is_in_file(true).await?;
    hub.until("the sensor is gone", |hub| {
        hub.state("sensor.bath_humidity").is_none()
    })
    .await?;
    // Not before twice its period and a bit.
    assert!(
        started.elapsed() >= Duration::from_millis(2200),
        "{:?}",
        started.elapsed()
    );
    is_in_file(false).await?;
    let is_back = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_back).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_is_awake_is_told_where_the_hub_is() -> TestResult {
    let mut bath = Modern::plug_in(bath()).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![bath.told()?])?
    })?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    bath.is_asked("Ws.SetConfig", 1).await?;
    let server = format!("ws://{}/api/shelly/ws", hub.visitors()?);
    assert_eq!(
        bath.asked_for("Ws.SetConfig"),
        [json!({"config": {"enable": true, "server": server, "ssl_ca": "*"}})]
    );
    bath.is_asked("Shelly.Reboot", 1).await?;
    // It goes to sleep. It is in the home, and calls when it wakes up.
    bath.unplug().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(hub.state("sensor.bath_humidity").as_deref(), Some("55.0"));
    bath.with(|model| model.status["humidity:0"]["rh"] = json!(64.0));
    let is_damp = async { hub.until_it_is("sensor.bath_humidity", "64.0").await };
    bath.wakes_up(hub.visitors()?, is_damp).await?;
    hub.stop().await
}

/// The household may have chosen one address for its devices, and the way to a
/// sensor may begin at another one.
#[tokio::test]
async fn a_sensor_is_told_the_address_at_which_the_hub_listens() -> TestResult {
    let bath = Modern::plug_in(bath()).await?;
    let hub = Hub::set_up(ShellyConfig {
        visitors: Some("127.0.0.2:0".parse()?),
        ..settings(vec![bath.told()?])?
    })?;
    bath.is_asked("Ws.SetConfig", 1).await?;
    let door = hub.visitors()?;
    assert_eq!(door.ip().to_string(), "127.0.0.2");
    let told = bath.asked_for("Ws.SetConfig");
    assert_eq!(
        told[0]["config"]["server"],
        json!(format!("ws://{door}/api/shelly/ws"))
    );
    hub.stop().await
}

#[tokio::test]
async fn something_that_happens_wakes_a_sensor_up() -> TestResult {
    let leak = format!("{}:0", cave_home_shelly::LEAK_SENSOR);
    let mut model = Model::new("shellyplussmoke", "SNSN-0031Z", "00005E005372")
        .called("Laundry")
        .having(
            "smoke:0",
            json!({"name": null}),
            json!({"alarm": false, "mute": false}),
        )
        .having(
            &leak,
            json!({"name": null}),
            json!({"alarm": false, "mute": false}),
        );
    model.status["sys"]["wakeup_period"] = json!(86_400);
    let laundry = Modern::plug_in(model).await?;
    let hub = Hub::with(Vec::new())?;
    let steps = async {
        hub.until_it_is("binary_sensor.laundry_smoke", "off")
            .await?;
        laundry.changes("smoke:0", json!({"alarm": true}));
        hub.until_it_is("binary_sensor.laundry_smoke", "on").await?;
        laundry.changes(&leak, json!({"alarm": true}));
        hub.until_it_is("binary_sensor.laundry_water_leak", "on")
            .await
    };
    laundry.wakes_up(hub.visitors()?, steps).await?;
    let class = |id: &str| hub.attribute(id, "device_class");
    assert_eq!(class("binary_sensor.laundry_smoke"), json!("smoke"));
    assert_eq!(class("binary_sensor.laundry_water_leak"), json!("moisture"));
    hub.stop().await
}

#[tokio::test]
async fn nobody_else_gets_in_by_calling() -> TestResult {
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            answer: Duration::from_millis(300),
            ..impatient()
        },
        ..settings(Vec::new())?
    })?;
    let door = hub.visitors()?;
    // A plug that is always awake is told an address, or is not in the home.
    let plug = Modern::plug_in(crate::relays::boiler()).await?;
    let asked = async { plug.is_asked("Shelly.GetStatus", 0).await };
    plug.wakes_up(door, async {
        asked.await?;
        plug.is_asked("Shelly.GetConfig", 1).await
    })
    .await?;
    // Somebody who says nothing of use, or too much.
    let guest = Modern::plug_in(bath()).await?;
    for text in [
        "hello".to_owned(),
        json!({"src": "me"}).to_string(),
        "x".repeat(300_000),
    ] {
        let mut line = guest.calls(door).await?;
        // The hub may hang up while it is being told.
        let _ = line.send(Message::Text(text.into())).await;
    }
    // And many who say nothing at all.
    let mut silent = Vec::new();
    for _ in 0..80 {
        silent.push(tokio::net::TcpStream::connect(door).await?);
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(hub.shown().is_empty(), "{:?}", hub.shown());
    // Others still find the door open.
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    guest.wakes_up(door, is_there).await?;
    drop(silent);
    hub.stop().await
}

/// A copy of the home leaves out what has such a name: it is half of a file.
#[tokio::test]
async fn a_file_that_is_not_finished_has_a_name_that_says_so() -> TestResult {
    let bath = Modern::plug_in(bath()).await?;
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    // The hub has lost its power while it was writing.
    let unfinished = memory.with_file_name(".shelly.json.unfinished");
    std::fs::write(&unfinished, "{")?;
    hub.look_after(ShellyConfig {
        memory: Some(memory.clone()),
        ..settings(Vec::new())?
    })?;
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_there).await?;
    hub.stop_adapter().await?;
    assert!(!unfinished.exists());
    assert!(std::fs::read_to_string(&memory)?.contains("humidity:0"));
    hub.stop().await
}

#[tokio::test]
async fn the_last_words_of_a_sensor_survive_a_restart() -> TestResult {
    let mut model = bath();
    model.config["wifi"] = json!({"sta": {"ssid": "the net of the house"}});
    model.config["sys"]["location"] = json!({"tz": "Etc/UTC", "lat": 1.5, "lon": 2.5});
    let bath = Modern::plug_in(model).await?;
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    let config = |devices| -> Result<ShellyConfig, crate::support::TestError> {
        Ok(ShellyConfig {
            memory: Some(memory.clone()),
            ..settings(devices)?
        })
    };
    hub.look_after(config(Vec::new())?)?;
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_there).await?;
    let mut hub = hub.restart().await?;
    // Nothing is in it that the home does not show.
    let kept = std::fs::read_to_string(&memory)?;
    assert!(kept.contains("humidity:0"), "{kept}");
    assert!(!kept.contains("wifi"), "{kept}");
    assert!(!kept.contains("location"), "{kept}");
    // And it is for the home only.
    let mode = std::fs::metadata(&memory)?.permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(
        hub.state("sensor.bath_humidity").as_deref(),
        Some("unavailable")
    );
    hub.look_after(config(Vec::new())?)?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    // The next call changes it, without a question.
    let asked = bath.asked_for("Shelly.GetConfig").len();
    bath.with(|model| model.status["humidity:0"]["rh"] = json!(48.0));
    let is_dry = async { hub.until_it_is("sensor.bath_humidity", "48.0").await };
    bath.wakes_up(hub.visitors()?, is_dry).await?;
    assert_eq!(bath.asked_for("Shelly.GetConfig").len(), asked);
    // A file that somebody has damaged is no reason not to start.
    let mut hub = hub.restart().await?;
    std::fs::write(&memory, "{")?;
    hub.look_after(config(Vec::new())?)?;
    bath.with(|model| model.status["humidity:0"]["rh"] = json!(50.0));
    let is_back = async { hub.until_it_is("sensor.bath_humidity", "50.0").await };
    bath.wakes_up(hub.visitors()?, is_back).await?;
    hub.stop().await
}

#[tokio::test]
async fn sensors_with_an_address_remember_which_they_are() -> TestResult {
    let bath = Modern::plug_in(bath()).await?;
    let mut model = crate::older::humidity();
    model.settings["name"] = json!("Attic");
    model.settings["wifi_sta"] = json!({"ssid": "the net of the house"});
    let attic = Classic::plug_in(model).await?;
    let devices =
        || -> Result<_, crate::support::TestError> { Ok(vec![attic.told()?, bath.told()?]) };
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    let config = |devices| -> Result<ShellyConfig, crate::support::TestError> {
        Ok(ShellyConfig {
            memory: Some(memory.clone()),
            ..settings(devices)?
        })
    };
    hub.look_after(config(devices()?)?)?;
    attic.is_asked("/cit/d", 1).await?;
    attic.tells(hub.changes()?).await?;
    hub.until_it_is("sensor.attic_humidity", "51.5").await?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    let mut hub = hub.restart().await?;
    let kept = std::fs::read_to_string(&memory)?;
    assert!(!kept.contains("net of the house"), "{kept}");
    assert!(!kept.contains("has_update"), "{kept}");
    // Both sleep now, and say nothing.
    attic.with(|model| model.fault = Some(Broken::Never));
    let devices = devices()?;
    drop(bath);
    hub.look_after(config(devices)?)?;
    hub.until_it_is("sensor.attic_humidity", "51.5").await?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    let adapter = hub.adapter.as_ref().ok_or("no adapter")?;
    let names = adapter.devices().into_iter().map(|device| device.name);
    let names: Vec<_> = names.flatten().collect();
    assert_eq!(names, ["Attic", "Bath"]);
    hub.stop().await
}

#[tokio::test]
async fn what_was_said_too_long_ago_is_not_shown() -> TestResult {
    let mut model = bath();
    model.status["sys"]["wakeup_period"] = json!(1);
    let bath = Modern::plug_in(model).await?;
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    let config = || -> Result<ShellyConfig, crate::support::TestError> {
        Ok(ShellyConfig {
            memory: Some(memory.clone()),
            ..settings(Vec::new())?
        })
    };
    hub.look_after(config()?)?;
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_there).await?;
    let mut hub = hub.restart().await?;
    // The file says when: an hour before.
    let mut kept: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&memory)?)?;
    let device = &mut kept["devices"]["00005E005371"];
    let heard = device["heard"].as_u64().ok_or("no time")?;
    device["heard"] = json!(heard - 3600);
    std::fs::write(&memory, kept.to_string())?;
    hub.look_after(config()?)?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(hub.state("sensor.bath_humidity"), None);
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_sleeps_is_left_alone() -> TestResult {
    let pause = Duration::from_secs(600);
    let mut sensor = Modern::plug_in(bath()).await?;
    let told = sensor.told()?;
    sensor.unplug().await;
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            first_pause: Duration::from_millis(300),
            longest_pause: pause,
            ..impatient()
        },
        ..settings(vec![told])?
    })?;
    // It has found the hub by itself before the hub has found it.
    let steps = async {
        hub.until_it_is("sensor.bath_humidity", "55.0").await?;
        hub.until_there_is_trouble().await
    };
    sensor.wakes_up(hub.visitors()?, steps).await?;
    sensor.plug_in_again().await?;
    sensor.is_asked("Shelly.GetDeviceInfo", 2).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sensor.lines(), 1);
    assert_eq!(sensor.asked_for("Shelly.GetDeviceInfo").len(), 2);
    hub.stop().await?;

    // One that says nothing for a while has gone to sleep.
    let server = "ws://192.0.2.10:8126/";
    sensor.with(|model| model.config["ws"] = json!({"enable": true, "server": server}));
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            longest_pause: pause,
            ..impatient()
        },
        ..settings(vec![sensor.told()?])?
    })?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    tokio::time::sleep(impatient().answer * 4).await;
    assert_eq!(sensor.lines(), 2);
    // It has a hub, and is not told another one.
    assert_eq!(sensor.asked_for("Ws.SetConfig"), [] as [Value; 0]);
    assert_eq!(hub.state("sensor.bath_humidity").as_deref(), Some("55.0"));
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_names_how_it_speaks_hears_it_again() -> TestResult {
    let hub = Hub::with(Vec::new())?;
    let door = hub.visitors()?;
    for (offered, is_heard) in [("json-rpc", true), ("chat,json-rpc", true), ("chat", false)] {
        let mut call = format!("ws://{door}/api/shelly/ws").into_client_request()?;
        let headers = call.headers_mut();
        headers.insert("Sec-WebSocket-Protocol", offered.parse()?);
        let stream = tokio::net::TcpStream::connect(door).await?;
        let line = tokio_tungstenite::client_async(call, stream).await;
        let named = line.ok().and_then(|(_, answer)| {
            let name = answer.headers().get("Sec-WebSocket-Protocol")?;
            name.to_str().map(str::to_owned).ok()
        });
        assert_eq!(
            named.as_deref(),
            is_heard.then_some("json-rpc"),
            "{offered}"
        );
    }
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_may_begin_with_what_has_happened() -> TestResult {
    let mut model = bath().having(
        "input:0",
        json!({"name": null, "type": "button"}),
        json!({"state": null}),
    );
    // It has a password, and wants none on a line it has opened itself.
    model.info["auth_en"] = json!(true);
    model.info["auth_domain"] = model.info["id"].clone();
    model.status["humidity:0"]["rh"] = json!(61.0);
    let bath = Modern::plug_in(model).await?;
    let hub = Hub::with(Vec::new())?;
    let change = json!({"humidity:0": {"rh": 61.0}});
    let is_there = async {
        hub.until_it_is("sensor.bath_humidity", "61.0").await?;
        hub.until_it_is("sensor.bath_temperature", "21.4").await
    };
    bath.wakes_up_saying(hub.visitors()?, "NotifyStatus", change, is_there)
        .await?;
    // Somebody presses a button, which wakes it up.
    let press = json!({"events": [
        {"component": "input:0", "id": 0, "event": "double_push", "ts": 1_700_000_100.5},
    ]});
    let is_heard = async {
        hub.until_it_has("event.bath_input", "event_type", json!("double_push"))
            .await
    };
    bath.wakes_up_saying(hub.visitors()?, "NotifyEvent", press, is_heard)
        .await?;
    hub.stop().await
}

/// How long the only thread of a test has worked within a while.
async fn work_of(pause: Duration) -> Duration {
    let work = || {
        tokio::runtime::Handle::current()
            .metrics()
            .worker_total_busy_duration(0)
    };
    let before = work();
    tokio::time::sleep(pause).await;
    work().saturating_sub(before)
}

#[tokio::test]
async fn a_sensor_with_an_empty_battery_costs_nothing() -> TestResult {
    let mut model = bath();
    model.status["sys"]["wakeup_period"] = json!(1);
    let mut bath = Modern::plug_in(model).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            longest_pause: Duration::from_secs(600),
            ..impatient()
        },
        ..settings(vec![bath.told()?])?
    })?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    bath.unplug().await;
    hub.until_it_is("sensor.bath_humidity", "unavailable")
        .await?;
    let work = work_of(Duration::from_secs(1)).await;
    assert!(work < Duration::from_millis(500), "{work:?}");
    assert_eq!(hub.trouble(), Some(cave_home_shelly::Trouble::Silent));
    // Somebody puts a new one in.
    let is_back = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_back).await?;
    hub.stop().await
}

#[tokio::test]
async fn those_who_do_not_get_in_make_room_for_others() -> TestResult {
    let hub = Hub::with(Vec::new())?;
    let door = hub.visitors()?;
    for number in 0..70 {
        let mac = format!("00005E0054{number:02}");
        let mut model = Model::new("shellyhtg3", "S3SN-0U12A", &mac);
        model.info["ver"] = json!("0.14.1");
        let old = Modern::plug_in(model).await?;
        let is_asked = async {
            old.is_asked("Shelly.GetDeviceInfo", 1).await?;
            // The answer is on its way.
            std::future::pending::<TestResult>().await
        };
        // The hub hangs up.
        let answer = old.wakes_up(door, is_asked).await;
        assert!(answer.is_err());
    }
    let bath = Modern::plug_in(bath()).await?;
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(door, is_there).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_relay_that_calls_before_the_hub_has_found_it_is_found() -> TestResult {
    let mut boiler = Modern::plug_in(crate::relays::boiler()).await?;
    let told = boiler.told()?;
    boiler.unplug().await;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![told])?
    })?;
    hub.until_there_is_trouble().await?;
    // It has power again, and calls first.
    let is_read = async {
        boiler.is_asked("Shelly.GetComponents", 1).await?;
        std::future::pending::<TestResult>().await
    };
    let answer = boiler.wakes_up(hub.visitors()?, is_read).await;
    assert!(answer.is_err());
    boiler.plug_in_again().await?;
    hub.until_it_is("switch.boiler", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_line_that_a_device_has_opened_needs_no_password() -> TestResult {
    let mut model = bath().locked("open sesame");
    model.status["sys"]["wakeup_period"] = json!(7200);
    let bath = Modern::plug_in(model).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            first_pause: Duration::from_secs(600),
            longest_pause: Duration::from_secs(600),
            ..impatient()
        },
        ..settings(vec![bath.told()?])?
    })?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    bath.is_asked("Shelly.Reboot", 1).await?;
    let asked = bath.asked_for("Shelly.GetConfig").len();
    // Something has changed, so the hub reads everything again.
    bath.with(|model| {
        model.status["sys"]["cfg_rev"] = json!(12);
        model.forgets();
    });
    let is_asked = async {
        bath.is_asked("Shelly.GetDeviceInfo", 2).await?;
        std::future::pending::<TestResult>().await
    };
    let answer = bath.wakes_up(hub.visitors()?, is_asked).await;
    // It asks for one all the same, and hears none.
    assert!(answer.is_err());
    assert_eq!(bath.asked_for("Shelly.GetConfig").len(), asked);
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_wakes_up_in_a_million_years_is_one() -> TestResult {
    let mut model = bath();
    model.status["sys"]["wakeup_period"] = json!(9_000_000_000_000_000_000_u64);
    let bath = Modern::plug_in(model).await?;
    let mut hub = Hub::with(Vec::new())?;
    for humidity in ["55.0", "60.0"] {
        let value: f64 = humidity.parse()?;
        bath.with(|model| model.status["humidity:0"]["rh"] = json!(value));
        let is_there = async { hub.until_it_is("sensor.bath_humidity", humidity).await };
        bath.wakes_up(hub.visitors()?, is_there).await?;
    }
    hub.stop_adapter().await?;
    let state = hub.state("sensor.bath_humidity");
    assert_eq!(state.as_deref(), Some("unavailable"));
    hub.stop().await
}

#[tokio::test]
async fn what_nobody_wants_any_more_leaves_the_file() -> TestResult {
    let bath = Modern::plug_in(bath()).await?;
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    let config = |devices| -> Result<ShellyConfig, crate::support::TestError> {
        Ok(ShellyConfig {
            memory: Some(memory.clone()),
            ..settings(devices)?
        })
    };
    hub.look_after(config(vec![bath.told()?])?)?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    let adapter = hub.adapter.as_ref().ok_or("no adapter")?;
    assert_eq!(adapter.devices()[0].mac.as_deref(), Some("00005E005371"));
    let mut hub = hub.restart().await?;
    let kept = || std::fs::read_to_string(&memory);
    assert!(kept()?.contains("00005E005371"));
    // The household has taken it out of the settings.
    hub.look_after(config(Vec::new())?)?;
    let mut hub = hub.restart().await?;
    assert!(!kept()?.contains("00005E005371"));

    // One that finds the hub by itself, and has been silent for too long.
    hub.look_after(config(Vec::new())?)?;
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_there).await?;
    let mut hub = hub.restart().await?;
    let mut old: serde_json::Value = serde_json::from_str(&kept()?)?;
    old["devices"]["00005E005371"]["heard"] = json!(1);
    std::fs::write(&memory, old.to_string())?;
    hub.look_after(config(Vec::new())?)?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let hub = hub.restart().await?;
    assert!(!kept()?.contains("00005E005371"));
    hub.stop().await
}

#[tokio::test]
async fn a_new_battery_ends_the_trouble() -> TestResult {
    let mut model = bath();
    model.status["sys"]["wakeup_period"] = json!(1);
    let mut bath = Modern::plug_in(model).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![bath.told()?])?
    })?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    bath.unplug().await;
    hub.until_it_is("sensor.bath_humidity", "unavailable")
        .await?;
    hub.until_it_has_trouble(cave_home_shelly::Trouble::Silent)
        .await?;
    bath.with(|model| model.status["sys"]["wakeup_period"] = json!(7200));
    let is_back = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_back).await?;
    hub.until_there_is_no_trouble().await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(hub.trouble(), None);
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_has_found_the_hub_is_no_trouble() -> TestResult {
    // The hub knows which one it is, or finds out once.
    for is_named in [true, false] {
        let mut bath = Modern::plug_in(bath()).await?;
        let mut told = bath.told()?;
        told.mac = is_named.then(|| "00005E005371".to_owned());
        bath.unplug().await;
        let hub = Hub::set_up(ShellyConfig {
            pace: impatient(),
            ..settings(vec![told])?
        })?;
        hub.until_there_is_trouble().await?;
        let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
        bath.wakes_up(hub.visitors()?, is_there).await?;
        if !is_named {
            let asked = bath.asked_for("Shelly.GetDeviceInfo").len();
            bath.plug_in_again().await?;
            bath.is_asked("Shelly.GetDeviceInfo", asked + 1).await?;
        }
        hub.until_there_is_no_trouble().await?;
        bath.unplug().await;
        // It sleeps, and nobody answers at its address.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(hub.trouble(), None);
        let state = hub.state("sensor.bath_humidity");
        assert_eq!(state.as_deref(), Some("55.0"));
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn an_older_sensor_that_is_back_and_asleep_again_is_no_trouble() -> TestResult {
    let attic = Classic::plug_in(crate::older::humidity()).await?;
    attic.with(|model| {
        model.settings["name"] = json!("Attic");
        model.settings["sleep_mode"] = json!({"period": 1, "unit": "m"});
    });
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    let config = || -> Result<ShellyConfig, crate::support::TestError> {
        Ok(ShellyConfig {
            memory: Some(memory.clone()),
            pace: impatient(),
            ..settings(vec![attic.told()?])?
        })
    };
    hub.look_after(config()?)?;
    attic.is_asked("/cit/d", 1).await?;
    attic.tells(hub.changes()?).await?;
    hub.until_it_is("sensor.attic_humidity", "51.5").await?;
    let mut hub = hub.restart().await?;
    // Its time is over in a moment.
    let mut kept: Value = serde_json::from_str(&std::fs::read_to_string(&memory)?)?;
    for device in kept["devices"].as_object_mut().into_iter().flatten() {
        let heard = device.1["heard"].as_u64().ok_or("no time")?;
        device.1["heard"] = json!(heard - 129);
    }
    std::fs::write(&memory, kept.to_string())?;
    attic.with(|model| model.fault = Some(Broken::Never));
    hub.look_after(config()?)?;
    hub.until_it_is("sensor.attic_humidity", "51.5").await?;
    hub.until_it_is("sensor.attic_humidity", "unavailable")
        .await?;
    hub.until_there_is_trouble().await?;
    // It wakes up, and is asleep before everything is read.
    attic.with(|model| model.fault = Some(Broken::NeverFor("/settings")));
    let asked = attic.asked_for("/settings").len();
    attic.tells(hub.changes()?).await?;
    attic.is_asked("/settings", asked + 1).await?;
    tokio::time::sleep(impatient().answer * 2).await;
    attic.with(|model| model.fault = Some(Broken::Never));
    attic.tells(hub.changes()?).await?;
    hub.until_it_is("sensor.attic_humidity", "51.5").await?;
    hub.until_there_is_no_trouble().await?;
    hub.stop().await
}

/// Whether the first device has had no trouble for `pause`.
async fn is_fine_for(hub: &Hub, pause: Duration) -> TestResult {
    let until = std::time::Instant::now() + pause;
    while std::time::Instant::now() < until {
        assert_eq!(hub.trouble(), None);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    Ok(())
}

#[tokio::test]
async fn a_sensor_whose_address_somebody_else_has_is_no_trouble() -> TestResult {
    let mut model = bath();
    model.status["sys"]["wakeup_period"] = json!(1);
    let mut place = Modern::plug_in(model).await?;
    let mut hub = Hub::empty()?;
    let memory = hub.scratch.path().join("shelly.json");
    let mut told = place.told()?;
    told.mac = Some("00005E005371".to_owned());
    let config = |devices| -> Result<ShellyConfig, crate::support::TestError> {
        Ok(ShellyConfig {
            memory: Some(memory.clone()),
            pace: impatient(),
            ..settings(devices)?
        })
    };
    hub.look_after(config(vec![told.clone()])?)?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    // The router has given its address to another one.
    place.unplug().await;
    place.with(|model| *model = Model::new("shellyhtg3", "S3SN-0U12A", "00005E0053EE"));
    place.plug_in_again().await?;
    hub.until_it_has_trouble(cave_home_shelly::Trouble::OtherDevice)
        .await?;
    let bath = Modern::plug_in(bath()).await?;
    let is_back = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_back).await?;
    place.unplug().await;
    hub.until_there_is_no_trouble().await?;
    // Also when the time is over that it had at its old address.
    tokio::time::sleep(Duration::from_millis(2300)).await;
    is_fine_for(&hub, Duration::from_millis(400)).await?;
    let mut hub = hub.restart().await?;
    hub.look_after(config(vec![told])?)?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_with_an_old_and_a_new_address_is_found() -> TestResult {
    let mut model = bath();
    model.status["sys"]["wakeup_period"] = json!(1);
    let mut old = Modern::plug_in(model).await?;
    let mut new = Modern::plug_in(bath()).await?;
    let told = vec![old.told()?, new.told()?];
    new.unplug().await;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(told)?
    })?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    old.unplug().await;
    hub.until_it_is("sensor.bath_humidity", "unavailable")
        .await?;
    new.plug_in_again().await?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_relay_is_in_trouble_until_the_home_has_it() -> TestResult {
    let mut boiler = Modern::plug_in(crate::relays::boiler()).await?;
    let told = boiler.told()?;
    boiler.unplug().await;
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            first_pause: Duration::from_millis(400),
            longest_pause: Duration::from_secs(600),
            ..impatient()
        },
        ..settings(vec![told])?
    })?;
    hub.until_there_is_trouble().await?;
    // It calls first, and is slow.
    let caller = Modern::plug_in(crate::relays::boiler()).await?;
    let slow = Fault::Slow(Duration::from_millis(450));
    caller.with(|model| {
        for name in ["Shelly.GetConfig", "Shelly.GetComponents"] {
            model.answers.insert(name.to_owned(), slow.clone());
        }
    });
    let steps = async {
        caller.is_asked("Shelly.GetDeviceInfo", 1).await?;
        boiler.plug_in_again().await?;
        boiler.is_asked("Shelly.GetDeviceInfo", 1).await?;
        for _ in 0..20 {
            let is_there = hub.state("switch.boiler").as_deref() == Some("off");
            assert!(is_there || hub.trouble().is_some());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        std::future::pending::<TestResult>().await
    };
    let answer = caller.wakes_up(hub.visitors()?, steps).await;
    assert!(answer.is_err());
    // A moment later, and not after the longest pause.
    hub.until_it_is("switch.boiler", "off").await?;
    assert_eq!(hub.trouble(), None);
    hub.stop().await
}

#[tokio::test]
async fn what_answers_at_its_address_comes_first() -> TestResult {
    let mut boiler = Modern::plug_in(crate::relays::boiler()).await?;
    let told = boiler.told()?;
    boiler.unplug().await;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![told])?
    })?;
    hub.until_there_is_trouble().await?;
    // Something with its name has called, and sleeps.
    let mut model = Model::new("shellyplus1pm", "SNSW-001P16EU", "00005E005301")
        .called("Guest")
        .having("humidity:0", json!({"name": null}), json!({"rh": 55.0}));
    model.status["sys"]["wakeup_period"] = json!(7200);
    let guest = Modern::plug_in(model).await?;
    let is_there = async { hub.until_it_is("sensor.guest_humidity", "55.0").await };
    guest.wakes_up(hub.visitors()?, is_there).await?;
    boiler.plug_in_again().await?;
    hub.until_it_is("switch.boiler", "off").await?;
    boiler.changes("switch:0", json!({"output": true}));
    hub.until_it_is("switch.boiler", "on").await?;
    assert_eq!(hub.state("sensor.guest_humidity"), None);
    // It calls again, and that changes nothing.
    let mut line = guest.calls(hub.visitors()?).await?;
    let params = guest.with(|model| model.status.clone());
    let id = "shellyplus1pm-00005e005301";
    let call = json!({"src": id, "method": "NotifyFullStatus", "params": params});
    line.send(Message::Text(call.to_string().into())).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(hub.state("switch.boiler").as_deref(), Some("on"));
    assert_eq!(hub.state("sensor.guest_humidity"), None);
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_calls_needs_no_password_at_its_address() -> TestResult {
    let mut bath = Modern::plug_in(bath().locked("open sesame")).await?;
    let mut told = bath.told()?;
    told.password = None;
    bath.unplug().await;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![told])?
    })?;
    hub.until_there_is_trouble().await?;
    // On a line of its own it wants none.
    bath.with(|model| model.password = None);
    let is_there = async { hub.until_it_is("sensor.bath_humidity", "55.0").await };
    bath.wakes_up(hub.visitors()?, is_there).await?;
    bath.with(|model| model.password = Some("open sesame".to_owned()));
    let asked = bath.asked_for("Shelly.GetDeviceInfo").len();
    bath.plug_in_again().await?;
    bath.is_asked("Shelly.GetDeviceInfo", asked + 1).await?;
    hub.until_there_is_no_trouble().await?;
    is_fine_for(&hub, Duration::from_millis(300)).await?;
    hub.stop().await
}

#[tokio::test]
async fn a_word_from_the_old_address_does_not_keep_the_new_one_out() -> TestResult {
    let mut model = bath();
    model.status["sys"]["wakeup_period"] = json!(1);
    let mut old = Modern::plug_in(model).await?;
    let mut new = Modern::plug_in(bath()).await?;
    let told = vec![old.told()?, new.told()?];
    new.unplug().await;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(told)?
    })?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    old.unplug().await;
    hub.until_it_is("sensor.bath_humidity", "unavailable")
        .await?;
    // It says who it is, and nothing more.
    let asked = old.asked_for("Shelly.GetConfig").len();
    old.with(|model| {
        model
            .answers
            .insert("Shelly.GetConfig".to_owned(), Fault::Never)
    });
    old.plug_in_again().await?;
    old.is_asked("Shelly.GetConfig", asked + 1).await?;
    old.unplug().await;
    new.plug_in_again().await?;
    hub.until_it_is("sensor.bath_humidity", "55.0").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_is_back_is_shown_when_everything_is_read() -> TestResult {
    let mut model = bath();
    model.status["sys"]["wakeup_period"] = json!(1);
    let mut bath = Modern::plug_in(model).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![bath.told()?])?
    })?;
    let id = "sensor.bath_humidity";
    hub.until_it_is(id, "55.0").await?;
    bath.unplug().await;
    hub.until_it_is(id, "unavailable").await?;
    // It says something while it is asked, and is asleep before it has said
    // everything.
    let asked = bath.asked_for("Shelly.GetConfig").len();
    let never = |model: &mut Model| {
        let config = "Shelly.GetConfig".to_owned();
        model.answers.insert(config, Fault::Never);
    };
    bath.with(never);
    bath.plug_in_again().await?;
    bath.is_asked("Shelly.GetConfig", asked + 1).await?;
    bath.changes("humidity:0", json!({"rh": 60.0}));
    tokio::time::sleep(Duration::from_millis(200)).await;
    bath.unplug().await;
    assert_eq!(hub.state(id).as_deref(), Some("unavailable"));
    bath.with(|model| model.answers.clear());
    bath.plug_in_again().await?;
    hub.until_it_is(id, "60.0").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_is_named_twice_and_has_called_keeps_both_addresses() -> TestResult {
    let mut places = [
        Modern::plug_in(crate::relays::boiler()).await?,
        Modern::plug_in(crate::relays::boiler()).await?,
    ];
    let mut told = Vec::new();
    for place in &mut places {
        told.push(place.told()?);
        place.unplug().await;
        // Both have time to find out that somebody has it.
        let slow = Fault::Slow(Duration::from_millis(250));
        place.with(|model| model.answers.insert("Shelly.GetStatus".to_owned(), slow));
    }
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(told)?
    })?;
    hub.until_there_is_trouble().await?;
    let mut model = Model::new("shellyplus1pm", "SNSW-001P16EU", "00005E005301")
        .called("Guest")
        .having("humidity:0", json!({"name": null}), json!({"rh": 55.0}));
    model.status["sys"]["wakeup_period"] = json!(7200);
    let guest = Modern::plug_in(model).await?;
    let is_there = async { hub.until_it_is("sensor.guest_humidity", "55.0").await };
    guest.wakes_up(hub.visitors()?, is_there).await?;
    for place in &mut places {
        place.plug_in_again().await?;
    }
    hub.until_it_is("switch.boiler", "off").await?;
    // One of the two has it, and the other says so.
    let troubles = || -> Vec<_> {
        let devices = hub.adapter.as_ref().map(cave_home_shelly::Shelly::devices);
        let devices = devices.into_iter().flatten();
        devices.map(|device| device.trouble).collect()
    };
    let twice = Some(cave_home_shelly::Trouble::Twice);
    within("the other says so", async {
        while !troubles().contains(&twice) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    // It takes over when the first one is gone.
    let first = usize::from(troubles()[0] == twice);
    places[first].unplug().await;
    places[1 - first].changes("switch:0", json!({"output": true}));
    hub.until_it_is("switch.boiler", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_relay_is_asked_at_its_address() -> TestResult {
    let mut boiler = Modern::plug_in(crate::relays::boiler()).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![boiler.told()?])?
    })?;
    let id = "switch.boiler";
    hub.until_it_is(id, "off").await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    // It starts again, and says nothing yet.
    boiler.unplug().await;
    boiler.with(|model| model.answers.insert("GET /shelly".to_owned(), Fault::Never));
    boiler.plug_in_again().await?;
    let caller = Modern::plug_in(crate::relays::boiler()).await?;
    caller.with(|model| model.status["switch:0"]["output"] = json!(true));
    let a_while = async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        Ok(())
    };
    assert!(caller.wakes_up(hub.visitors()?, a_while).await.is_err());
    assert_ne!(hub.state(id).as_deref(), Some("on"));
    boiler.with(|model| model.answers.clear());
    hub.until_it_is(id, "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_relay_does_not_wait_for_somebody_who_is_slow() -> TestResult {
    let mut boiler = Modern::plug_in(crate::relays::boiler()).await?;
    let told = boiler.told()?;
    boiler.unplug().await;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![told])?
    })?;
    hub.until_there_is_trouble().await?;
    let mut model = crate::relays::boiler();
    let slow = Fault::Slow(Duration::from_millis(400));
    model
        .answers
        .insert("BluTrv.GetRemoteConfig".to_owned(), slow);
    model.page = 100;
    model.components = (200..300)
        .map(|id| {
            json!({
                "key": format!("blutrv:{id}"), "status": {},
                "config": {"addr": format!("00:00:5e:00:53:{:02x}", id - 200)},
            })
        })
        .collect();
    let caller = Modern::plug_in(model).await?;
    let steps = async {
        caller.is_asked("BluTrv.GetRemoteConfig", 1).await?;
        boiler.plug_in_again().await?;
        hub.until_it_is("switch.boiler", "off").await
    };
    // It is asked no more as soon as the relay is found.
    let answer = caller.wakes_up(hub.visitors()?, steps).await;
    assert!(caller.asked_for("BluTrv.GetRemoteConfig").len() < 50);
    if answer.is_err() {
        hub.until_it_is("switch.boiler", "off").await?;
    }
    assert_eq!(hub.trouble(), None);
    hub.stop().await
}
