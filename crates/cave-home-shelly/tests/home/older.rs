// SPDX-License-Identifier: Apache-2.0
//! Devices of the first generation.

use crate::classic::{Classic, Fault, Model};
use crate::support::{Changes, Hub, TestResult, impatient, quick, settings};
use cave_home_shelly::{Changes as Door, Pace, Setting, ShellyConfig};
use serde_json::json;
use std::time::Duration;

/// A plug that measures.
pub fn washer() -> Model {
    let mut model = Model::new("SHPLG-S", "00005E005311")
        .called("Washer")
        .having("relay_0", "output", "", json!(0))
        .having("relay_0", "power", "W", json!(0.0))
        .having("relay_0", "energy", "Wmin", json!(90_000))
        .having("relay_0", "overpower", "", json!(0))
        .having("device", "deviceTemp", "C", json!(27.1))
        .having("device", "overtemp", "", json!(0))
        .having("device", "cfgChanged", "", json!(0));
    model.settings["relays"] = json!([{"name": null, "appliance_type": "General"}]);
    model.status["relays"] = json!([{"ison": false, "overpower": false}]);
    model.status["meters"] = json!([{"power": 0.0, "total": 90_000}]);
    model
}

#[tokio::test]
async fn an_older_plug_is_in_the_home() -> TestResult {
    let washer = Classic::plug_in(washer()).await?;
    let hub = Hub::with(vec![washer.told()?])?;
    hub.until_it_is("switch.washer", "off").await?;
    let shown = hub.shown();
    let expected = [
        ("binary_sensor.washer_overload", "off"),
        ("sensor.washer_energy", "1.5000"),
        ("sensor.washer_power", "0.0"),
        ("switch.washer", "off"),
        ("update.washer_update", "off"),
    ];
    let expected = expected.map(|(id, state)| (id.to_owned(), state.to_owned()));
    assert_eq!(shown, expected);
    let entity = hub
        .home
        .entities()
        .get("switch.washer")
        .ok_or("no switch")?;
    assert_eq!(entity.unique_id, "00005E005311-relay_0");
    let device = entity.device_id.and_then(|id| hub.home.devices().get(&id));
    let device = device.ok_or("no device")?;
    assert_eq!(device.model.as_deref(), Some("Shelly Plug S"));
    assert_eq!(device.sw_version.as_deref(), Some("1.14.0"));

    hub.call("switch.turn_on", "switch.washer", json!({}))
        .await?;
    // What it answers is how it is.
    hub.until_it_is("switch.washer", "on").await?;
    assert_eq!(washer.asked_for("/relay"), ["/relay/0?turn=on"]);
    hub.stop().await
}

#[tokio::test]
async fn its_messages_are_heard_as_they_come() -> TestResult {
    let washer = Classic::plug_in(washer()).await?;
    let mut config = settings(vec![washer.told()?])?;
    // Nobody asks it within this test.
    config.pace.ask = Duration::from_secs(600);
    let hub = Hub::set_up(config)?;
    hub.until_it_is("switch.washer", "off").await?;
    let changes = hub.changes()?;
    let asked = washer.asked_for("/status").len();
    washer.with(|model| {
        model.set("relay_0", "output", json!(1));
        model.set("relay_0", "power", json!(2100.5));
        model.set("device", "overtemp", json!(1));
    });
    washer.tells(changes).await?;
    hub.until_it_is("switch.washer", "on").await?;
    hub.until_it_is("sensor.washer_power", "2100.5").await?;
    hub.until_it_is("binary_sensor.washer_overheating", "on")
        .await?;
    assert_eq!(washer.asked_for("/status").len(), asked);
    // What is no message of a device changes nothing.
    washer.sends(b"\x50\x1e\x00\x00\xff{}", changes).await?;
    washer.sends(&[0xff; 1400], changes).await?;
    washer.with(|model| model.set("relay_0", "output", json!(0)));
    washer.tells(changes).await?;
    hub.until_it_is("switch.washer", "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn it_says_more_when_it_is_asked_in_a_message() -> TestResult {
    let mut model = washer();
    model.answers_messages = true;
    let washer = Classic::plug_in(model).await?;
    let hub = Hub::with(vec![washer.told()?])?;
    // This is nowhere in its status.
    hub.until_it_is("binary_sensor.washer_overheating", "off")
        .await?;
    hub.stop().await
}

#[tokio::test]
async fn without_messages_it_is_asked_again_and_again() -> TestResult {
    let washer = Classic::plug_in(washer()).await?;
    let hub = Hub::set_up(ShellyConfig {
        changes: None,
        ..settings(vec![washer.told()?])?
    })?;
    hub.until_it_is("switch.washer", "off").await?;
    washer.with(|model| model.status["relays"][0]["ison"] = json!(true));
    hub.until_it_is("switch.washer", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn messages_for_everybody_in_the_house_arrive() -> TestResult {
    let washer = Classic::plug_in(washer()).await?;
    let mut config = settings(vec![washer.told()?])?;
    config.pace.ask = Duration::from_secs(600);
    let Some(changes) = config.changes.take() else {
        return Err("no door".into());
    };
    // All programs of this computer that listen to everybody hear them.
    let listen = std::net::SocketAddr::from(([0, 0, 0, 0], changes.listen.port()));
    config.changes = Some(Door {
        listen,
        networks: vec!["127.0.0.1".parse()?],
    });
    let hub = Hub::set_up(config)?;
    hub.until_it_is("switch.washer", "off").await?;
    washer.with(|model| model.set("relay_0", "output", json!(1)));
    let everybody = (
        std::net::Ipv4Addr::new(224, 0, 1, 187),
        hub.changes()?.port(),
    );
    let within_house = std::net::UdpSocket::bind("127.0.0.1:0")?;
    within_house.set_multicast_loop_v4(true)?;
    washer.tells(everybody.into()).await?;
    hub.until_it_is("switch.washer", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_button_counts_how_often_it_is_pressed() -> TestResult {
    let mut model = Model::new("SHIX3-1", "00005E005312")
        .called("Stairs")
        .having("input_0", "input", "", json!(0))
        .having("input_0", "inputEvent", "", json!("S"))
        .having("input_0", "inputEventCnt", "", json!(4))
        .having("input_1", "input", "", json!(1))
        .having("input_1", "inputEvent", "", json!(""))
        .having("input_1", "inputEventCnt", "", json!(0));
    model.shelly["num_inputs"] = json!(2);
    model.settings["inputs"] = json!([
        {"name": null, "btn_type": "momentary"}, {"name": "Cellar door", "btn_type": "toggle"},
    ]);
    model.status["inputs"] = json!([
        {"input": 0, "event": "S", "event_cnt": 4}, {"input": 1, "event": "", "event_cnt": 0},
    ]);
    let stairs = Classic::plug_in(model).await?;
    let mut config = settings(vec![stairs.told()?])?;
    config.pace.ask = Duration::from_secs(600);
    let hub = Hub::set_up(config)?;
    // An old press is none.
    hub.until_it_is("event.stairs_input_1", "unknown").await?;
    hub.until_it_is("binary_sensor.stairs_cellar_door", "on")
        .await?;
    assert_eq!(hub.state("binary_sensor.stairs_input_1"), None);
    let mut clicks = Changes::told_by(&hub.home, "shelly.click");
    stairs.with(|model| {
        model.set("input_0", "inputEvent", json!("SL"));
        model.set("input_0", "inputEventCnt", json!(5));
    });
    stairs.tells(hub.changes()?).await?;
    hub.until_it_has("event.stairs_input_1", "event_type", json!("single_long"))
        .await?;
    let data = clicks.data().ok_or("no click")?;
    assert_eq!(
        (&data["channel"], &data["click_type"], &data["generation"]),
        (&json!(1), &json!("single_long"), &json!(1))
    );
    // It says the same again, as it does every quarter of a minute.
    stairs.tells(hub.changes()?).await?;
    stairs.with(|model| model.set("input_1", "input", json!(0)));
    stairs.tells(hub.changes()?).await?;
    hub.until_it_is("binary_sensor.stairs_cellar_door", "off")
        .await?;
    assert!(clicks.data().is_none());
    hub.stop().await
}

#[tokio::test]
async fn a_bulb_changes_between_white_and_colours() -> TestResult {
    let mut model = Model::new("SHCB-1", "00005E005313").called("Bulb");
    for (name, value) in [
        ("output", json!(1)),
        ("red", json!(255)),
        ("green", json!(100)),
        ("blue", json!(0)),
        ("gain", json!(50)),
        ("brightness", json!(80)),
        ("colorTemp", json!(4000)),
        ("effect", json!(1)),
        ("mode", json!("color")),
    ] {
        model = model.having("light_0", name, "", value);
    }
    model.settings["lights"] = json!([{"name": null}]);
    model.status["lights"] = json!([{
        "ison": true, "red": 255, "green": 100, "blue": 0, "gain": 50, "brightness": 80,
        "temp": 4000, "effect": 1, "mode": "color",
    }]);
    let bulb = Classic::plug_in(model).await?;
    let hub = Hub::with(vec![bulb.told()?])?;
    hub.until_it_is("light.bulb", "on").await?;
    let shown = hub.attributes("light.bulb");
    for (name, value) in [
        ("supported_color_modes", json!(["color_temp", "rgb"])),
        ("color_mode", json!("rgb")),
        ("rgb_color", json!([255, 100, 0])),
        ("brightness", json!(128)),
        ("effect", json!("Meteor Shower")),
        ("supported_features", json!(36)),
        ("min_color_temp_kelvin", json!(3000)),
        ("color_temp_kelvin", json!(null)),
    ] {
        assert_eq!(shown[name], value, "{name}");
    }
    hub.call("light.turn_on", "light.bulb", json!({"brightness": 255}))
        .await?;
    hub.until_it_has("light.bulb", "brightness", json!(255))
        .await?;
    // Both, because it is one of them and will be the other one day.
    assert_eq!(
        bulb.asked_for("/light"),
        ["/light/0?brightness=100&gain=100&turn=on"]
    );
    let calls = [
        json!({"color_temp_kelvin": 3500, "transition": 60}),
        json!({"effect": "Flash"}),
        json!({"rgb_color": [1, 2, 3]}),
    ];
    for data in calls {
        hub.call("light.turn_on", "light.bulb", data).await?;
    }
    assert_eq!(
        bulb.asked_for("/light")[1..],
        [
            "/light/0?mode=white&temp=3500&transition=5000&turn=on",
            "/light/0?effect=3&mode=color&turn=on",
            // It has colours already.
            "/light/0?blue=3&green=2&red=1&turn=on",
        ]
    );
    hub.until_it_has("light.bulb", "rgb_color", json!([1, 2, 3]))
        .await?;
    let unknown = json!({"effect": "Candle"});
    let why = hub.refused("light.turn_on", "light.bulb", unknown).await?;
    assert!(why.contains("the device cannot do that"), "{why}");
    hub.stop().await
}

#[tokio::test]
async fn an_older_blind_is_a_blind_and_no_relays() -> TestResult {
    let mut model = Model::new("SHSW-25", "00005E005314")
        .called("Kitchen")
        .having("relay_0", "input", "", json!(0))
        .having("relay_1", "input", "", json!(0))
        .having("roller_0", "roller", "", json!("stop"))
        .having("roller_0", "rollerPos", "", json!(100))
        .having("roller_0", "rollerPower", "W", json!(0.0));
    model.shelly["num_outputs"] = json!(2);
    model.settings["mode"] = json!("roller");
    model.settings["rollers"] = json!([{"positioning": true, "button_type": "toggle"}]);
    model.status["rollers"] = json!([{"state": "stop", "current_pos": 100, "power": 0.0}]);
    model.status["relays"] = json!([{"ison": false}, {"ison": false}]);
    model.status["inputs"] = json!([{"input": 0}, {"input": 0}]);
    let kitchen = Classic::plug_in(model).await?;
    let hub = Hub::with(vec![kitchen.told()?])?;
    hub.until_it_is("cover.kitchen", "open").await?;
    assert_eq!(
        hub.attributes("cover.kitchen"),
        json!({
            "device_class": "shutter", "supported_features": 15, "is_closed": false,
            "current_position": 100, "friendly_name": "Kitchen",
        })
    );
    assert_eq!(hub.state("switch.kitchen"), None);
    kitchen.with(|model| model.set("roller_0", "roller", json!("close")));
    kitchen.tells(hub.changes()?).await?;
    hub.until_it_is("cover.kitchen", "closing").await?;
    hub.call("cover.stop_cover", "cover.kitchen", json!({}))
        .await?;
    hub.until_it_is("cover.kitchen", "open").await?;
    hub.call(
        "cover.set_cover_position",
        "cover.kitchen",
        json!({"position": 40}),
    )
    .await?;
    hub.until_it_has("cover.kitchen", "current_position", json!(40))
        .await?;
    assert_eq!(
        kitchen.asked_for("/roller"),
        ["/roller/0?go=stop", "/roller/0?go=to_pos&roller_pos=40"]
    );
    hub.stop().await
}

#[tokio::test]
async fn a_password_goes_only_to_the_device_it_is_for() -> TestResult {
    let mut model = washer();
    model.shelly["auth"] = json!(true);
    model.password = Some(("keeper", "open sesame"));
    let mut washer = Classic::plug_in(model).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![cave_home_shelly::ShellyDevice {
            mac: Some("00005e005311".to_owned()),
            ..washer.told()?
        }])?
    })?;
    hub.until_it_is("switch.washer", "off").await?;
    // Another device has its address now.
    washer.unplug().await;
    washer.with(|model| {
        model.shelly["mac"] = json!("00005E0053EE");
        model.status["mac"] = json!("00005E0053EE");
    });
    washer.plug_in_again().await?;
    let asked = washer.asked_for("/s").len();
    washer
        .is_asked("/shelly", washer.asked_for("/shelly").len() + 2)
        .await?;
    hub.until_it_is("switch.washer", "unavailable").await?;
    let asked = washer.asked_for("/s").split_off(asked);
    let others: Vec<_> = asked.iter().filter(|path| *path != "/shelly").collect();
    // One look may have been on its way.
    assert!(others.len() <= 1, "{others:?}");
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_does_not_do_it_says_so() -> TestResult {
    let washer = Classic::plug_in(washer()).await?;
    let hub = Hub::with(vec![washer.told()?])?;
    hub.until_it_is("switch.washer", "off").await?;
    washer.with(|model| model.fault = Some(Fault::Raw("<html>".to_owned())));
    let why = hub
        .refused("switch.turn_on", "switch.washer", json!({}))
        .await?;
    assert!(why.contains("it did not take the command"), "{why}");
    washer.with(|model| model.fault = Some(Fault::Refuses));
    let why = hub
        .refused("switch.turn_on", "switch.washer", json!({}))
        .await?;
    assert!(why.contains("it did not take the command"), "{why}");
    assert_eq!(hub.state("switch.washer").as_deref(), Some("off"));
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_has_moved_is_found_by_its_message() -> TestResult {
    let mut old = Classic::plug_in_at("127.0.0.1:0", washer()).await?;
    let port = old.address.port();
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![old.told()?])?
    })?;
    hub.until_it_is("switch.washer", "off").await?;
    old.unplug().await;
    hub.until_it_is("switch.washer", "unavailable").await?;
    let mut model = washer();
    model.status["relays"][0]["ison"] = json!(true);
    model.set("relay_0", "output", json!(1));
    let new = Classic::plug_in_at(&format!("127.0.0.2:{port}"), model).await?;
    new.tells(hub.changes()?).await?;
    hub.until_it_is("switch.washer", "on").await?;
    let adapter = hub.adapter.as_ref().ok_or("no adapter")?;
    let devices = adapter.devices();
    assert_eq!(devices[0].address.to_string(), format!("127.0.0.2:{port}"));
    assert_eq!(
        (devices[0].name.as_deref(), devices[0].trouble),
        (Some("Washer"), None)
    );
    hub.stop().await
}

fn humidity() -> Model {
    let mut model = Model::new("SHHT-1", "00005E005315")
        .called("Bath")
        .having("sensor_0", "extTemp", "F", json!(73.4))
        .having("sensor_0", "extTemp", "C", json!(23.0))
        .having("sensor_0", "humidity", "", json!(51.5))
        .having("sensor_0", "sensorError", "", json!(0))
        .having("device", "battery", "", json!(87))
        .having("device", "cfgChanged", "", json!(0));
    model.settings["sleep_mode"] = json!({"period": 12, "unit": "h"});
    model
}

#[tokio::test]
async fn an_older_sensor_sleeps_and_is_not_gone() -> TestResult {
    let bath = Classic::plug_in(humidity()).await?;
    let hub = Hub::with(vec![bath.told()?])?;
    // It was awake when it was added.
    bath.is_asked("/cit/d", 1).await?;
    bath.tells(hub.changes()?).await?;
    hub.until_it_is("sensor.bath_temperature", "23.0").await?;
    hub.until_it_is("sensor.bath_battery", "87").await?;
    assert_eq!(hub.state("sensor.bath_temperature_2"), None);
    // It goes to sleep: nobody answers any more, and nobody asks.
    bath.with(|model| model.fault = Some(Fault::Never));
    let asked = bath.asked_for("/").len();
    tokio::time::sleep(quick().longest_pause * 4).await;
    assert_eq!(
        hub.state("sensor.bath_temperature").as_deref(),
        Some("23.0")
    );
    assert_eq!(bath.asked_for("/").len(), asked);
    bath.with(|model| model.set("sensor_0", "humidity", json!(77.0)));
    bath.tells(hub.changes()?).await?;
    hub.until_it_is("sensor.bath_humidity", "77.0").await?;
    // The sensor in it is broken.
    bath.with(|model| model.set("sensor_0", "humidity", json!(999)));
    bath.tells(hub.changes()?).await?;
    hub.until_it_is("sensor.bath_humidity", "unavailable")
        .await?;
    assert_eq!(hub.state("sensor.bath_battery").as_deref(), Some("87"));
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_that_sleeps_when_it_is_added_comes_when_it_wakes_up() -> TestResult {
    let mut bath = Classic::plug_in(humidity()).await?;
    let told = bath.told()?;
    bath.unplug().await;
    let slow = Pace {
        first_pause: Duration::from_millis(10),
        longest_pause: Duration::from_secs(600),
        ..impatient()
    };
    let hub = Hub::set_up(ShellyConfig {
        pace: slow,
        ..settings(vec![told])?
    })?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    bath.plug_in_again().await?;
    // The hub does not know its number, and tries.
    bath.tells(hub.changes()?).await?;
    bath.is_asked("/cit/d", 1).await?;
    bath.tells(hub.changes()?).await?;
    hub.until_it_is("sensor.bath_humidity", "51.5").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_radiator_has_a_thermostat() -> TestResult {
    let mut model = Model::new("SHTRV-01", "00005E005316")
        .called("Radiator")
        .having("sensor_0", "temp", "C", json!(19.5))
        .having("sensor_0", "targetTemp", "C", json!(21.0))
        .having("device", "valveError", "", json!(0))
        .having("device", "mode", "", json!(1))
        .having("device", "status", "", json!(1))
        .having("device", "battery", "", json!(64))
        .having("device", "valvePos", "%", json!(35.0));
    model.settings["sleep_mode"] = json!({"period": 60, "unit": "m"});
    model.settings["thermostats"] = json!([{
        "target_t": {"enabled": true, "value": 21.0, "units": "C"},
        "schedule_profile_names": ["Weekday", "Holiday"],
    }]);
    let radiator = Classic::plug_in(model).await?;
    let hub = Hub::with(vec![radiator.told()?])?;
    radiator.is_asked("/cit/d", 1).await?;
    radiator.tells(hub.changes()?).await?;
    hub.until_it_is("climate.radiator", "heat").await?;
    let shown = hub.attributes("climate.radiator");
    for (name, value) in [
        ("temperature", json!(21.0)),
        ("current_temperature", json!(19.5)),
        ("hvac_action", json!("heating")),
        ("preset_modes", json!(["none", "Weekday", "Holiday"])),
        ("preset_mode", json!("Weekday")),
        ("supported_features", json!(401)),
    ] {
        assert_eq!(shown[name], value, "{name}");
    }
    assert_eq!(
        hub.state("number.radiator_valve_position").as_deref(),
        Some("35.0")
    );
    let id = "climate.radiator";
    let adapter = hub.adapter.as_ref().ok_or("no adapter")?;
    let mode = |mode: &str| Setting::HvacMode(mode.to_owned());
    adapter.set(id, Setting::Temperature(22.5)).await?;
    radiator.tells(hub.changes()?).await?;
    hub.until_it_has(id, "temperature", json!(22.5)).await?;
    // Off is as cold as it gets, and on is as warm as it was.
    adapter.set(id, mode("off")).await?;
    radiator.tells(hub.changes()?).await?;
    hub.until_it_is(id, "off").await?;
    adapter.set(id, mode("heat")).await?;
    radiator.tells(hub.changes()?).await?;
    hub.until_it_has(id, "temperature", json!(22.5)).await?;
    adapter
        .set(id, Setting::PresetMode("Holiday".to_owned()))
        .await?;
    adapter
        .set(id, Setting::PresetMode("none".to_owned()))
        .await?;
    adapter
        .set("number.radiator_valve_position", Setting::Number(50.0))
        .await?;
    assert_eq!(
        radiator.asked_for("/thermostat"),
        [
            "/thermostat/0?target_t=22.5&target_t_enabled=1",
            "/thermostat/0?target_t=4.0&target_t_enabled=1",
            "/thermostat/0?target_t=22.5&target_t_enabled=1",
            "/thermostat/0?schedule=1&schedule_profile=2",
            "/thermostat/0?schedule=0",
            "/thermostat/0?pos=50",
        ]
    );
    hub.stop().await
}

#[tokio::test]
async fn sensors_for_doors_water_and_smoke_have_their_classes() -> TestResult {
    let leak = cave_home_shelly::LEAK_SENSOR;
    let mut hubs = Vec::new();
    for (model, mac, value, more, class, id) in [
        (
            "SHDW-2",
            "00005E005317",
            "dwIsOpened",
            "vibration",
            "opening",
            "door",
        ),
        ("SHWT-1", "00005E005318", leak, "", "moisture", "water_leak"),
        ("SHSM-01", "00005E005319", "smoke", "", "smoke", "smoke"),
        (
            "SHMOS-01",
            "00005E00531A",
            "motion",
            "vibration",
            "motion",
            "motion",
        ),
    ] {
        let mut sensor =
            Model::new(model, mac)
                .called("Attic")
                .having("sensor_0", value, "", json!(-1));
        if !more.is_empty() {
            sensor = sensor.having("sensor_0", more, "", json!(0));
        }
        sensor.settings["sleep_mode"] = json!({"period": 12, "unit": "h"});
        let sensor = Classic::plug_in(sensor).await?;
        let hub = Hub::with(vec![sensor.told()?])?;
        sensor.is_asked("/cit/d", 1).await?;
        sensor.tells(hub.changes()?).await?;
        let id = format!("binary_sensor.attic_{id}");
        // It does not know it yet.
        hub.until_it_is(&id, "unavailable").await?;
        for (value_now, state) in [(1, "on"), (0, "off")] {
            sensor.with(|model| model.set("sensor_0", value, json!(value_now)));
            sensor.tells(hub.changes()?).await?;
            hub.until_it_is(&id, state).await?;
        }
        assert_eq!(hub.attribute(&id, "device_class"), json!(class));
        hubs.push(hub);
    }
    for hub in hubs {
        hub.stop().await?;
    }
    Ok(())
}
