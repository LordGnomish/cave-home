// SPDX-License-Identifier: Apache-2.0
//! Devices of the first generation.

use crate::classic::{Classic, Fault, Model};
use crate::support::{
    Changes, Hub, TestError, TestResult, impatient, own_address, quick, settings, within,
};
use cave_home_shelly::{Changes as Door, Pace, Password, ShellyConfig, ShellyDevice, Trouble};
use serde_json::json;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpListener;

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
        ("sensor.washer_energy", "1.5"),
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
    assert_eq!(
        hub.device("switch.washer")?,
        json!({
            "config_entries": ["shelly"], "identifiers": [["shelly", "00005E005311"]],
            "connections": [["mac", "00:00:5e:00:53:11"]], "manufacturer": "Shelly", "model": "Shelly Plug S",
            "name": "Washer", "hw_version": "gen1", "sw_version": "1.14.0",
        })
    );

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
    hub.stop().await?;

    // Not at first: it is asked again as long as it does not tell by itself.
    washer.with(|model| model.answers_messages = false);
    let hub = Hub::with(vec![washer.told()?])?;
    hub.until_it_is("switch.washer", "off").await?;
    assert_eq!(hub.state("binary_sensor.washer_overheating"), None);
    washer.with(|model| model.answers_messages = true);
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
    assert_eq!(hub.state("event.stairs_cellar_door"), None);
    assert_eq!(
        hub.attribute("event.stairs_input_1", "event_types"),
        json!([
            "single",
            "double",
            "triple",
            "long",
            "single_long",
            "long_single"
        ])
    );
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
    assert_eq!(data["device"], json!("shelly-00005E005312"));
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
    model.settings["mode"] = json!("color");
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
        (
            "effect_list",
            json!(["Off", "Meteor Shower", "Gradual Change", "Flash"]),
        ),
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
        .having("relay_0", "output", "", json!(0))
        .having("relay_0", "input", "", json!(0))
        .having("relay_1", "output", "", json!(0))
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
    let ids = hub.shown().into_iter().map(|(id, _)| id);
    let ids: Vec<_> = ids.collect();
    assert_eq!(
        ids,
        [
            "binary_sensor.kitchen_input_1",
            "binary_sensor.kitchen_input_2",
            "cover.kitchen",
            "sensor.kitchen_power",
            "update.kitchen_update"
        ]
    );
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
        ..settings(vec![ShellyDevice {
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
    // Its new address has the same port, so that has to be free at both.
    let (place, mut old) = within("a port that is free twice", async {
        loop {
            let place = TcpListener::bind("127.0.0.2:0").await?;
            let before = SocketAddr::new(own_address().ip(), place.local_addr()?.port());
            if let Ok(old) = Classic::plug_in_at(&before.to_string(), washer()).await {
                return Ok::<_, TestError>((place, old));
            }
        }
    })
    .await??;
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
    let new = Classic::plug_in_on(place, model).await?;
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

pub fn humidity() -> Model {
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
async fn an_older_blind_without_a_position_is_where_it_went() -> TestResult {
    let mut model = Model::new("SHSW-25", "00005E005323")
        .called("Attic")
        .having("roller_0", "roller", "", json!("stop"))
        .having("roller_0", "rollerPos", "", json!(101));
    model.settings["mode"] = json!("roller");
    model.settings["rollers"] = json!([{"positioning": false}]);
    model.status["rollers"] = json!([{"state": "stop", "last_direction": ""}]);
    let attic = Classic::plug_in(model).await?;
    let mut config = settings(vec![attic.told()?])?;
    // Nobody asks it within this test.
    config.pace.ask = Duration::from_secs(600);
    config.pace.look = Duration::from_secs(600);
    let hub = Hub::set_up(config)?;
    let id = "cover.attic";
    // It has just got its power.
    hub.until_it_is(id, "unknown").await?;
    // Somebody closes it at the wall: its messages say that it goes down, and
    // that it has stopped, and not where.
    for (moves, state) in [("close", "closing"), ("stop", "closed")] {
        attic.with(|model| model.set("roller_0", "roller", json!(moves)));
        attic.tells(hub.changes()?).await?;
        hub.until_it_is(id, state).await?;
    }
    assert_eq!(hub.attribute(id, "assumed_state"), json!(true));
    // Its answer to a command has that as well.
    attic.with(|model| model.status["rollers"][0]["last_direction"] = json!("open"));
    hub.call("cover.open_cover", id, json!({})).await?;
    hub.until_it_is(id, "opening").await?;
    attic.with(|model| model.set("roller_0", "roller", json!("stop")));
    attic.tells(hub.changes()?).await?;
    hub.until_it_is(id, "open").await?;
    hub.stop().await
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
    // It does not say whether there is an update while it sleeps.
    assert_eq!(hub.state("update.bath_update"), None);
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
    // The temperature is that of the thermostat, and no sensor of its own.
    assert_eq!(hub.state("sensor.radiator_temperature"), None);
    let id = "climate.radiator";
    let warm = json!({"temperature": 22.5});
    hub.call("climate.set_temperature", id, warm).await?;
    radiator.tells(hub.changes()?).await?;
    hub.until_it_has(id, "temperature", json!(22.5)).await?;
    // Off is as cold as it gets, and on is as warm as it was.
    hub.call("climate.turn_off", id, json!({})).await?;
    radiator.tells(hub.changes()?).await?;
    hub.until_it_is(id, "off").await?;
    let mode = json!({"hvac_mode": "heat"});
    hub.call("climate.set_hvac_mode", id, mode).await?;
    radiator.tells(hub.changes()?).await?;
    hub.until_it_has(id, "temperature", json!(22.5)).await?;
    for preset in ["Holiday", "none"] {
        let preset = json!({"preset_mode": preset});
        hub.call("climate.set_preset_mode", id, preset).await?;
    }
    let valve = "number.radiator_valve_position";
    hub.call("number.set_value", valve, json!({"value": 50}))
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
    radiator.with(|model| model.set("device", "valveError", json!(1)));
    radiator.tells(hub.changes()?).await?;
    hub.until_it_is(id, "unavailable").await?;
    assert_eq!(hub.state(valve).as_deref(), Some("unavailable"));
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

#[tokio::test]
async fn an_older_box_with_two_relays_has_two_parts() -> TestResult {
    let mut model = Model::new("SHSW-25", "00005E005321")
        .called("Cellar")
        .having("relay_0", "output", "", json!(1))
        .having("relay_0", "power", "W", json!(8.5))
        .having("relay_1", "output", "", json!(0))
        .having("relay_1", "power", "W", json!(0.0))
        .having("device", "voltage", "V", json!(229.5));
    model.shelly["num_outputs"] = json!(2);
    model.settings["mode"] = json!("relay");
    model.settings["relays"] = json!([
        {"name": "Ceiling", "appliance_type": "Lights"}, {"name": null, "appliance_type": "Heating"},
    ]);
    model.status["relays"] = json!([{"ison": true}, {"ison": false}]);
    model.status["meters"] = json!([{"power": 8.5}, {"power": 0.0}]);
    let cellar = Classic::plug_in(model).await?;
    let hub = Hub::with(vec![cellar.told()?])?;
    hub.until_it_is("light.ceiling", "on").await?;
    hub.until_it_is("switch.cellar_channel_2", "off").await?;
    assert_eq!(hub.state("sensor.ceiling_power").as_deref(), Some("8.5"));
    assert_eq!(
        hub.attribute("light.ceiling", "supported_color_modes"),
        json!(["onoff"])
    );
    assert_eq!(hub.attribute("light.ceiling", "color_mode"), json!("onoff"));
    assert_eq!(
        hub.device("light.ceiling")?,
        json!({
            "config_entries": ["shelly"], "identifiers": [["shelly", "00005E005321-relay_0"]], "connections": [],
            "manufacturer": "Shelly", "model": "Shelly 2.5", "name": "Ceiling", "part_of": "Cellar",
        })
    );
    assert_eq!(hub.device("update.cellar_update")?["name"], json!("Cellar"));
    hub.call("switch.turn_on", "switch.cellar_channel_2", json!({}))
        .await?;
    hub.until_it_is("switch.cellar_channel_2", "on").await?;
    hub.call("light.turn_off", "light.ceiling", json!({}))
        .await?;
    hub.until_it_is("light.ceiling", "off").await?;
    assert_eq!(
        cellar.asked_for("/relay"),
        ["/relay/1?turn=on", "/relay/0?turn=off"]
    );
    hub.stop().await
}

#[tokio::test]
async fn an_older_meter_has_three_phases() -> TestResult {
    let mut model = Model::new("SHEM-3", "00005E005322").called("Meter").having(
        "relay_0",
        "output",
        "",
        json!(0),
    );
    let blocks = ["emeter_0", "emeter_1", "emeter_2"];
    for (block, power) in blocks.into_iter().zip([120.5, -1.0, 999.0]) {
        model = model
            .having(block, "power", "W", json!(power))
            .having(block, "energy", "Wh", json!(1500.0))
            .having(block, "energyReturned", "Wh", json!(20.0))
            .having(block, "voltage", "V", json!(230.1))
            .having(block, "current", "A", json!(-1));
    }
    model.shelly["num_outputs"] = json!(1);
    model.shelly["num_emeters"] = json!(3);
    model.settings["relays"] = json!([{"name": null, "appliance_type": "General"}]);
    model.settings["emeters"] = json!([{"name": null}, {"name": null}, {"name": "Garage"}]);
    model.status["relays"] = json!([{"ison": false}]);
    let meter = Classic::plug_in(model).await?;
    let hub = Hub::with(vec![meter.told()?])?;
    hub.until_it_is("switch.meter", "off").await?;
    meter.tells(hub.changes()?).await?;
    hub.until_it_is("sensor.meter_phase_a_power", "120.5")
        .await?;
    for (id, state) in [
        // It gives one watt back.
        ("sensor.meter_phase_b_power", "-1.0"),
        ("sensor.garage_power", "999.0"),
        ("sensor.meter_phase_a_energy", "1.5"),
        ("sensor.meter_phase_a_energy_returned", "0.02"),
        ("sensor.meter_phase_a_voltage", "230.1"),
        // It does not know this one.
        ("sensor.meter_phase_a_current", "unavailable"),
    ] {
        assert_eq!(hub.state(id).as_deref(), Some(state), "{id}");
    }
    hub.stop().await
}

#[tokio::test]
async fn older_lamps_are_told_in_their_own_way() -> TestResult {
    // A strip with four colours.
    let mut model = Model::new("SHRGBW2", "00005E005323").called("Strip");
    for (name, value) in [
        ("output", json!(0)),
        ("red", json!(10)),
        ("green", json!(20)),
        ("blue", json!(30)),
        ("white", json!(40)),
        ("gain", json!(100)),
        ("effect", json!(0)),
        ("mode", json!("color")),
    ] {
        model = model.having("light_0", name, "", value);
    }
    model.settings["mode"] = json!("color");
    model.settings["lights"] = json!([{"name": null}]);
    model.status["lights"] = json!([{"ison": false}]);
    let strip = Classic::plug_in(model).await?;
    // And a dimmer with a button on the wall.
    let mut model = Model::new("SHDM-2", "00005E005324")
        .called("Dimmer")
        .having("light_0", "output", "", json!(1))
        .having("light_0", "brightness", "%", json!(60))
        .having("light_0", "power", "W", json!(12.0))
        .having("light_0", "input", "", json!(0))
        .having("light_0", "inputEvent", "", json!(""))
        .having("light_0", "inputEventCnt", "", json!(0));
    model.settings["lights"] = json!([{"name": null, "btn_type": "detached"}]);
    model.status["lights"] = json!([{"ison": true, "brightness": 60}]);
    let dimmer = Classic::plug_in(model).await?;
    let hub = Hub::with(vec![strip.told()?, dimmer.told()?])?;
    hub.until_it_is("light.strip", "off").await?;
    hub.until_it_is("light.dimmer", "on").await?;
    hub.until_it_is("event.dimmer_input", "unknown").await?;
    assert_eq!(
        hub.attribute("event.dimmer_input", "event_types"),
        json!(["single", "long"])
    );
    let shown = hub.attributes("light.dimmer");
    assert_eq!(shown["supported_color_modes"], json!(["brightness"]));
    assert_eq!(shown["brightness"], json!(153));
    assert_eq!(shown["supported_features"], json!(32));
    let data = json!({"rgbw_color": [1, 2, 3, 4], "brightness_pct": 50});
    hub.call("light.turn_on", "light.strip", data).await?;
    hub.until_it_has("light.strip", "rgbw_color", json!([1, 2, 3, 4]))
        .await?;
    assert_eq!(
        strip.asked_for("/color"),
        ["/color/0?blue=3&gain=50&green=2&red=1&turn=on&white=4"]
    );
    let data = json!({"brightness_pct": 30, "transition": 2});
    hub.call("light.turn_on", "light.dimmer", data).await?;
    hub.until_it_has("light.dimmer", "brightness", json!(76))
        .await?;
    let data = json!({"transition": 0.5});
    hub.call("light.turn_off", "light.dimmer", data).await?;
    hub.until_it_is("light.dimmer", "off").await?;
    assert_eq!(
        dimmer.asked_for("/light"),
        [
            "/light/0?brightness=30&transition=2000&turn=on",
            "/light/0?transition=500&turn=off",
        ]
    );
    hub.stop().await
}

#[tokio::test]
async fn a_button_with_a_battery_is_heard_the_first_time() -> TestResult {
    let mut model = Model::new("SHBTN-2", "00005E005325")
        .called("Bedside")
        .having("input_0", "input", "", json!(0))
        .having("input_0", "inputEvent", "", json!("SS"))
        .having("input_0", "inputEventCnt", "", json!(7))
        .having("device", "battery", "%", json!(92))
        .having("device", "wakeupEvent", "", json!(["button"]));
    model.settings["sleep_mode"] = json!({"period": 12, "unit": "h"});
    let button = Classic::plug_in(model).await?;
    let hub = Hub::with(vec![button.told()?])?;
    let mut clicks = Changes::told_by(&hub.home, "shelly.click");
    button.is_asked("/cit/d", 1).await?;
    button.tells(hub.changes()?).await?;
    hub.until_it_has("event.bedside_button", "event_type", json!("double"))
        .await?;
    assert_eq!(
        hub.attribute("event.bedside_button", "event_types"),
        json!(["single", "double", "triple", "long"])
    );
    let data = clicks.data().ok_or("no click")?;
    assert_eq!(data["click_type"], json!("double"));
    // It says the same a few times before it sleeps.
    button.tells(hub.changes()?).await?;
    button.with(|model| model.set("device", "battery", json!(91)));
    button.tells(hub.changes()?).await?;
    hub.until_it_is("sensor.bedside_battery", "91").await?;
    assert!(clicks.data().is_none());
    hub.stop().await
}

/// What is different about a device.
type Change = fn(&mut Model);

#[tokio::test]
async fn an_older_device_with_a_trouble_says_which() -> TestResult {
    let long = format!("{{\"a\": \"{}\"}}", "x".repeat(300_000));
    let locked = |model: &mut Model| {
        model.shelly["auth"] = json!(true);
        model.password = Some(("admin", "open sesame"));
    };
    let steps: [(Change, Option<Fault>, Trouble); 5] = [
        (locked, None, Trouble::NoPassword),
        (
            |model| model.shelly["fw"] = json!("20200101-112003/v1.5.0-gcb84623"),
            None,
            Trouble::TooOld,
        ),
        (
            |_| {},
            Some(Fault::Raw("<html>printer</html>".to_owned())),
            Trouble::Strange,
        ),
        (|_| {}, Some(Fault::Raw(long)), Trouble::Strange),
        (|_| {}, Some(Fault::Never), Trouble::Silent),
    ];
    for (change, fault, trouble) in steps {
        let plug = Classic::plug_in(washer()).await?;
        let told = plug.told()?;
        plug.with(|model| {
            change(model);
            model.fault = fault;
        });
        let hub = Hub::set_up(ShellyConfig {
            pace: impatient(),
            ..settings(vec![told])?
        })?;
        hub.until_it_has_trouble(trouble).await?;
        assert_eq!(hub.shown(), []);
        plug.with(|model| *model = washer());
        hub.until_it_is("switch.washer", "off").await?;
        assert_eq!(hub.trouble(), None);
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_wrong_password_for_an_older_device_is_not_tried_over_and_over() -> TestResult {
    let mut model = washer();
    model.shelly["auth"] = json!(true);
    model.password = Some(("admin", "open sesame"));
    let washer = Classic::plug_in(model).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            wrong_password: Duration::from_secs(600),
            ..impatient()
        },
        ..settings(vec![ShellyDevice {
            password: Some(Password::new("open barley")),
            ..washer.told()?
        }])?
    })?;
    hub.until_it_has_trouble(Trouble::WrongPassword).await?;
    let asked = washer.asked_for("/").len();
    // It goes on telling how it is.
    for _ in 0..3 {
        washer.tells(hub.changes()?).await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(washer.asked_for("/").len(), asked);
    hub.stop().await
}

#[tokio::test]
async fn a_message_moves_no_device_that_has_a_password_or_is_not_known() -> TestResult {
    let mut model = washer();
    model.shelly["auth"] = json!(true);
    model.password = Some(("admin", "open sesame"));
    let mut washer = Classic::plug_in(model).await?;
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![washer.told()?])?
    })?;
    hub.until_it_is("switch.washer", "off").await?;
    washer.unplug().await;
    hub.until_it_is("switch.washer", "unavailable").await?;
    // Whoever says so may be somebody else, who would hear the password then.
    let other = Classic::plug_in_at("127.0.0.2:0", self::washer()).await?;
    let is_where_it_was = |hub: &Hub, address: String| {
        let devices = hub.adapter.as_ref().map(cave_home_shelly::Shelly::devices);
        devices.is_some_and(|devices| devices[0].address.to_string() == address)
    };
    other.tells(hub.changes()?).await?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(is_where_it_was(&hub, washer.address.to_string()));
    assert_eq!(other.asked_for("/"), Vec::<String>::new());
    hub.stop().await?;

    // Any device could be the one that has not answered yet.
    let hub = Hub::set_up(ShellyConfig {
        pace: impatient(),
        ..settings(vec![ShellyDevice {
            password: None,
            ..washer.told()?
        }])?
    })?;
    hub.until_it_has_trouble(Trouble::Silent).await?;
    other.tells(hub.changes()?).await?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(is_where_it_was(&hub, washer.address.to_string()));
    hub.stop().await
}

#[tokio::test]
async fn many_messages_are_no_reason_to_ask_more_often() -> TestResult {
    let washer = Classic::plug_in(washer()).await?;
    washer.with(|model| model.fault = Some(Fault::Raw("<html>".to_owned())));
    let pause = Duration::from_secs(600);
    let hub = Hub::set_up(ShellyConfig {
        pace: Pace {
            first_pause: pause,
            longest_pause: pause,
            ..impatient()
        },
        ..settings(vec![washer.told()?])?
    })?;
    hub.until_it_has_trouble(Trouble::Strange).await?;
    for _ in 0..20 {
        washer.tells(hub.changes()?).await?;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(washer.asked_for("/"), ["/shelly"]);
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_tells_is_asked_less_often() -> TestResult {
    let washer = Classic::plug_in(washer()).await?;
    let mut config = settings(vec![washer.told()?])?;
    config.pace.look = Duration::from_secs(600);
    let hub = Hub::set_up(config)?;
    // It is asked again and again until it has told something by itself.
    washer.is_asked("/status", 4).await?;
    washer.tells(hub.changes()?).await?;
    hub.until_it_is("binary_sensor.washer_overheating", "off")
        .await?;
    tokio::time::sleep(quick().ask * 2).await;
    let asked = washer.asked_for("/status").len();
    tokio::time::sleep(quick().ask * 4).await;
    assert_eq!(washer.asked_for("/status").len(), asked);
    hub.stop().await
}

#[tokio::test]
async fn a_long_message_is_heard_to_its_end() -> TestResult {
    let mut model = washer();
    // The last value is behind some thousand characters.
    model.values.remove(0);
    for _ in 0..300 {
        model = model.having("relay_0", "something", "", json!(12.5));
    }
    let model = model.having("relay_0", "output", "", json!(1));
    let washer = Classic::plug_in(model).await?;
    let mut config = settings(vec![washer.told()?])?;
    config.pace.ask = Duration::from_secs(600);
    let hub = Hub::set_up(config)?;
    hub.until_it_is("switch.washer", "off").await?;
    washer.tells(hub.changes()?).await?;
    hub.until_it_is("switch.washer", "on").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_sensor_at_the_mains_has_no_battery_and_its_probes_have_numbers() -> TestResult {
    let mut model = Model::new("SHHT-1", "00005E005326")
        .called("Pond")
        .having("sensor_0", "extTemp", "C", json!(11.0))
        .having("sensor_1", "extTemp", "C", json!(12.0))
        .having("sensor_2", "humidity", "%", json!(80.0))
        .having("device", "battery", "%", json!(100));
    model.settings["external_power"] = json!(1);
    model.settings["sleep_mode"] = json!({"period": 12, "unit": "h"});
    let pond = Classic::plug_in(model).await?;
    let hub = Hub::with(vec![pond.told()?])?;
    pond.is_asked("/cit/d", 1).await?;
    pond.tells(hub.changes()?).await?;
    hub.until_it_is("sensor.pond_temperature_2", "12.0").await?;
    let shown = hub.shown();
    let expected = [
        ("sensor.pond_humidity", "80.0"),
        ("sensor.pond_temperature_1", "11.0"),
        ("sensor.pond_temperature_2", "12.0"),
    ];
    let expected = expected.map(|(id, state)| (id.to_owned(), state.to_owned()));
    assert_eq!(shown, expected);
    hub.stop().await
}

#[tokio::test]
async fn new_settings_of_an_older_device_are_read_once() -> TestResult {
    let washer = Classic::plug_in(washer()).await?;
    let mut config = settings(vec![washer.told()?])?;
    config.pace.ask = Duration::from_secs(600);
    let hub = Hub::set_up(config)?;
    let changes = hub.changes()?;
    hub.until_it_is("switch.washer", "off").await?;
    // The first number it says is no change.
    washer.tells(changes).await?;
    hub.until_it_is("binary_sensor.washer_overheating", "off")
        .await?;
    tokio::time::sleep(quick().settle * 5).await;
    assert_eq!(washer.asked_for("/settings").len(), 1);
    washer.with(|model| {
        model.settings["name"] = json!("Table");
        model.settings["relays"][0]["appliance_type"] = json!("lights");
        model.set("device", "cfgChanged", json!(1));
        model.set("device", "overtemp", json!(1));
        model.set("relay_0", "output", json!(1));
        model.status["relays"][0]["ison"] = json!(true);
    });
    for _ in 0..3 {
        washer.tells(changes).await?;
    }
    hub.until("it is a lamp", |hub| {
        let states = hub.home.states();
        let lamp = states
            .get("light.table")
            .or_else(|| states.get("light.washer"));
        lamp.is_some_and(|lamp| lamp.state == "on" && lamp.name() == "Table")
    })
    .await?;
    assert!(hub.home.entities().get("switch.washer").is_none());
    // What it has only told is not forgotten.
    hub.until_it_is("binary_sensor.washer_overheating", "on")
        .await?;
    tokio::time::sleep(quick().settle * 5).await;
    assert_eq!(washer.asked_for("/settings").len(), 2);
    hub.stop().await
}

#[tokio::test]
async fn new_settings_of_a_device_that_does_not_answer() -> TestResult {
    let changes = |model: &mut Model| {
        model.set("device", "cfgChanged", json!(1));
        model.fault = Some(Fault::Never);
    };
    let washer = Classic::plug_in(washer()).await?;
    let bath = Classic::plug_in(humidity()).await?;
    let mut config = settings(vec![washer.told()?, bath.told()?])?;
    config.pace.ask = Duration::from_secs(600);
    config.pace.answer = Duration::from_millis(500);
    let hub = Hub::set_up(config)?;
    bath.is_asked("/cit/d", 1).await?;
    hub.until_it_is("switch.washer", "off").await?;
    for device in [&washer, &bath] {
        device.tells(hub.changes()?).await?;
    }
    hub.until_it_is("sensor.bath_humidity", "51.5").await?;
    hub.until_it_is("binary_sensor.washer_overheating", "off")
        .await?;
    for device in [&washer, &bath] {
        device.with(changes);
        device.tells(hub.changes()?).await?;
    }
    hub.until_it_is("switch.washer", "unavailable").await?;
    // The sensor has gone to sleep in between.
    bath.is_asked("/settings", 2).await?;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(hub.state("sensor.bath_humidity").as_deref(), Some("51.5"));
    hub.stop().await
}

#[tokio::test]
async fn one_question_without_an_answer_is_nothing_yet() -> TestResult {
    let washer = Classic::plug_in(washer()).await?;
    let mut config = settings(vec![washer.told()?])?;
    config.pace.answer = Duration::from_millis(500);
    config.pace.first_pause = Duration::from_millis(300);
    let hub = Hub::set_up(config)?;
    hub.until_it_is("switch.washer", "off").await?;
    let mut states = Changes::of(&hub.home);
    washer.with(|model| model.fault = Some(Fault::Never));
    let asked = washer.asked_for("/status").len();
    washer.is_asked("/status", asked + 1).await?;
    washer.with(|model| {
        model.fault = None;
        model.status["relays"][0]["ison"] = json!(true);
    });
    hub.until_it_is("switch.washer", "on").await?;
    let states = states.so_far("switch.washer");
    let states: Vec<_> = states.iter().map(|state| &state["state"]).collect();
    assert_eq!(states, ["on"]);
    // It was asked who it is before anything else, and only once.
    assert_eq!(washer.asked_for("/shelly").len(), 2);
    assert_eq!(washer.asked_for("/settings").len(), 1);
    hub.stop().await
}
