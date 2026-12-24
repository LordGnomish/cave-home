// SPDX-License-Identifier: Apache-2.0
//! The devices behind a box and what they are in the home.

use crate::support::{House, Scratch, TestResult, config, home_in, quick, until, within};
use crate::tahoma::Tahoma;
use cave_home_cover::DeviceClass;
use cave_home_cover::somfy::{Somfy, SomfyConfig, Wish};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;

pub const AWNING: &str = "io://1234-1234-1234/1";
pub const WIND: &str = "io://1234-1234-1234/2";

/// A device as the box describes it. `states` that are `null` are those it
/// knows and has not said yet.
pub fn device(
    url: &str,
    label: &str,
    kind: [&str; 2],
    commands: &[&str],
    states: &[(&str, Value)],
) -> Value {
    let said = states.iter().filter(|(_, value)| !value.is_null());
    let said: Vec<Value> = said
        .map(|(name, value)| json!({ "name": name, "type": 3, "value": value }))
        .collect();
    let commands: Vec<Value> = commands
        .iter()
        .map(|name| json!({ "commandName": name, "nparams": 0 }))
        .collect();
    let known: Vec<Value> = states
        .iter()
        .map(|(name, _)| json!({ "name": name }))
        .collect();
    json!({
        "deviceURL": url, "label": label, "available": true, "enabled": true,
        "definition": {
            "uiClass": kind[0], "widgetName": kind[1], "commands": commands, "states": known,
        },
        "states": said, "attributes": [],
    })
}

const MOVES: [&str; 4] = ["open", "close", "stop", "setClosure"];

pub fn awning() -> Value {
    device(
        AWNING,
        "Terrace awning",
        ["Awning", "PositionableHorizontalAwning"],
        &["deploy", "undeploy", "stop", "setDeployment", "my"],
        &[
            ("core:DeploymentState", json!(40)),
            ("core:OpenClosedState", json!("open")),
        ],
    )
}

pub fn wind() -> Value {
    device(
        WIND,
        "Roof",
        ["WindSensor", "WindSpeedSensor"],
        &[],
        &[
            ("core:WindSpeedState", json!(2.5)),
            ("core:SensorDefectState", json!("noDefect")),
            ("core:BatteryLevelState", json!("80%")),
            ("core:RSSILevelState", json!(63.4)),
        ],
    )
}

pub fn shutter(url: &str, label: &str) -> Value {
    device(
        url,
        label,
        ["RollerShutter", "PositionableRollerShutter"],
        &MOVES,
        &[
            ("core:ClosureState", json!(100)),
            ("core:OpenClosedState", json!("closed")),
        ],
    )
}

pub fn garage_door() -> Value {
    device(
        "io://1234-1234-1234/7",
        "Garage",
        ["GarageDoor", "PositionableGarageDoor"],
        &MOVES,
        &[
            ("core:ClosureState", json!(100)),
            ("core:OpenClosedUnknownState", json!("closed")),
        ],
    )
}

#[tokio::test]
async fn an_awning_is_a_cover_with_a_button_for_its_position() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    let id = "cover.terrace_awning";
    assert_eq!(house.state(id), "open");
    for (name, expected) in [
        ("device_class", json!("awning")),
        ("current_position", json!(40)),
        ("is_closed", json!(false)),
        ("friendly_name", json!("Terrace awning")),
        // Open, close, a position and stop.
        ("supported_features", json!(15)),
        ("assumed_state", Value::Null),
    ] {
        assert_eq!(house.attribute(id, name), expected, "{name}");
    }
    assert_eq!(house.state("button.terrace_awning_my_position"), "unknown");
    assert_eq!(house.state("binary_sensor.terrace_awning_problem"), "off");
    // It has moved, and somebody has done that at the wall.
    house.tahoma.says(AWNING, "core:DeploymentState", 0);
    house.tahoma.says(AWNING, "core:OpenClosedState", "closed");
    house.until_state(id, "closed").await?;
    assert_eq!(house.attribute(id, "current_position"), json!(0));
    house.stop().await
}

/// What the box counts from the open end, the home counts from the closed one.
#[tokio::test]
async fn blinds_shutters_and_curtains_have_their_class_and_position() -> TestResult {
    let closure = |place: i64| [("core:ClosureState", json!(place))];
    let kinds = [
        ("Curtain", "curtain"),
        ("ExteriorScreen", "blind"),
        ("RollerShutter", "shutter"),
        ("Screen", "blind"),
        ("Shutter", "shutter"),
        ("SwingingShutter", "shutter"),
        ("Window", "window"),
        ("GarageDoor", "garage"),
        ("AdjustableSlatsRollerShutter", "blind"),
        ("ExteriorVenetianBlind", "blind"),
    ];
    let devices = kinds.iter().map(|(kind, _)| {
        device(
            &format!("io://1234-1234-1234/{kind}"),
            kind,
            [kind, "Unheard"],
            &MOVES,
            &closure(30),
        )
    });
    let house = House::with(devices.collect()).await?;
    for (kind, class) in kinds {
        let id = format!("cover.{}", kind.to_lowercase());
        assert_eq!(house.attribute(&id, "device_class"), json!(class), "{kind}");
        assert_eq!(
            house.attribute(&id, "current_position"),
            json!(70),
            "{kind}"
        );
        assert_eq!(house.state(&id), "open", "{kind}");
    }
    house.stop().await
}

#[tokio::test]
async fn slats_have_a_position_of_their_own() -> TestResult {
    let url = "io://1234-1234-1234/3";
    let commands = [&MOVES[..], &["setOrientation"]].concat();
    let house = House::with(vec![device(
        url,
        "Study",
        ["ExteriorVenetianBlind", "PositionableExteriorVenetianBlind"],
        &commands,
        &[
            ("core:ClosureState", json!(100)),
            ("core:OpenClosedState", json!("closed")),
            ("core:SlateOrientationState", json!(25)),
        ],
    )])
    .await?;
    let id = "cover.study";
    assert_eq!(house.attribute(id, "current_tilt_position"), json!(75));
    let to = json!({ "tilt_position": 10 });
    house.call("cover.set_cover_tilt_position", id, to).await?;
    house
        .until("the slats turn", || {
            house.attribute(id, "current_tilt_position") == json!(10)
        })
        .await?;
    assert_eq!(
        house.tahoma.orders(),
        [(url.to_owned(), "setOrientation".to_owned(), json!([90]))]
    );
    house.stop().await
}

/// 108 is the position somebody has saved, and 124 one that nobody knows.
#[tokio::test]
async fn a_position_that_is_none_is_not_shown() -> TestResult {
    let place = |number: u32, place: i64, more: (&str, Value)| {
        device(
            &format!("io://1234-1234-1234/{number}"),
            &format!("Window {number}"),
            ["RollerShutter", "PositionableRollerShutter"],
            &MOVES,
            &[("core:ClosureState", json!(place)), more],
        )
    };
    let house = House::with(vec![
        place(1, 108, ("core:Memorized1PositionState", json!(60))),
        place(2, 108, ("core:X", json!(1))),
        place(3, 124, ("core:TargetClosureState", json!(100))),
        place(4, 124, ("core:X", json!(1))),
        place(5, 101, ("core:X", json!(1))),
    ])
    .await?;
    for (number, position, state) in [
        (1, json!(40), "open"),
        (2, Value::Null, "unknown"),
        (3, json!(0), "closed"),
        (4, Value::Null, "unknown"),
        (5, Value::Null, "unknown"),
    ] {
        let id = format!("cover.window_{number}");
        assert_eq!(
            house.attribute(&id, "current_position"),
            position,
            "{number}"
        );
        assert_eq!(house.state(&id), state, "{number}");
    }
    house.stop().await
}

/// One with RTS takes orders and says nothing: nobody knows where it is.
#[tokio::test]
async fn a_blind_that_never_answers_is_unknown() -> TestResult {
    let url = "rts://1234-1234-1234/1";
    let mut kitchen = device(
        url,
        "Kitchen",
        ["RollerShutter", "UpDownRollerShutter"],
        &["open", "close", "stop", "my"],
        &[],
    );
    kitchen["definition"]["commands"][0]["nparams"] = json!(1);
    let house = House::with(vec![kitchen]).await?;
    let id = "cover.kitchen";
    assert_eq!(house.state(id), "unknown");
    assert_eq!(house.attribute(id, "assumed_state"), json!(true));
    assert_eq!(house.attribute(id, "current_position"), Value::Null);
    assert_eq!(house.attribute(id, "supported_features"), json!(11));
    // It cannot tell of a problem either.
    assert_eq!(house.state("binary_sensor.kitchen_problem"), "");
    house.call("cover.open_cover", id, Value::Null).await?;
    // The box is to be done with it at once, and not in half a minute.
    let expected = (url.to_owned(), "open".to_owned(), json!([0]));
    assert_eq!(house.tahoma.orders(), [expected]);
    house.until_heard().await?;
    assert_eq!(house.state(id), "unknown");
    house.stop().await
}

/// A motor of which the box does not know what it moves may be one of a gate.
#[tokio::test]
async fn a_gate_is_one_until_the_household_says_something_else() -> TestResult {
    let motor = |number: u32, label: &str| motor(&format!("rts://1234-1234-1234/{number}"), label);
    let wish = |name: Option<&str>, class| Wish {
        name: name.map(str::to_owned),
        class: Some(class),
        ..Wish::default()
    };
    let devices = vec![motor(1, "Motor"), motor(2, "Store"), garage_door()];
    let house = House::set_up(devices, |config| {
        config.wishes = [
            ("Store", wish(Some("Balcony"), DeviceClass::Awning)),
            ("Garage", wish(None, DeviceClass::Blind)),
        ]
        .map(|(name, wish)| (name.to_owned(), wish))
        .into();
    })
    .await?;
    for (id, class) in [
        ("cover.motor", "gate"),
        ("cover.balcony", "awning"),
        // The box knows better, and it does not close with the blinds.
        ("cover.garage", "garage"),
    ] {
        assert_eq!(house.attribute(id, "device_class"), json!(class), "{id}");
    }
    house.stop().await
}

/// The settings of a household that says that `label` is an awning.
pub fn as_awning(config: &mut SomfyConfig, label: &str) {
    let wish = Wish {
        name: None,
        class: Some(DeviceClass::Awning),
        ..Wish::default()
    };
    config.wishes.insert(label.to_owned(), wish);
}

/// A motor that knows only up and down, and may move anything. These are the
/// commands of a real one, in the recordings of Home Assistant 2026.12.3
/// (`tests/components/overkiz/fixtures/setup`).
pub fn motor(url: &str, label: &str) -> Value {
    let commands = ["up", "down", "stop"];
    device(url, label, ["Generic", "RTSGeneric"], &commands, &[])
}

/// The box says how many parameters a command takes. The last one of a motor
/// with RTS is how long the box waits, and some have none.
#[tokio::test]
async fn a_motor_gets_no_parameter_that_it_does_not_take() -> TestResult {
    let mut takes = motor("rts://1234-1234-1234/1", "One");
    for command in takes["definition"]["commands"]
        .as_array_mut()
        .ok_or("no commands")?
    {
        command["nparams"] = json!(1);
    }
    let house = House::with(vec![takes, motor("rts://1234-1234-1234/2", "Two")]).await?;
    house
        .call("cover.open_cover", "cover.one", Value::Null)
        .await?;
    house
        .call("cover.open_cover", "cover.two", Value::Null)
        .await?;
    let orders = house.tahoma.orders();
    let orders: Vec<_> = orders.iter().map(|one| (&*one.1, one.2.clone())).collect();
    assert_eq!(orders, [("up", json!([0])), ("up", json!([]))]);
    house.stop().await
}

/// Two kinds of motors say "open" when they are closed. Their position is right.
#[tokio::test]
async fn an_awning_that_is_in_is_closed_whatever_else_it_says() -> TestResult {
    let states = [
        ("core:DeploymentState", json!(0)),
        ("core:OpenClosedState", json!("open")),
    ];
    let house = House::with(vec![
        device(
            AWNING,
            "Terrace awning",
            ["Awning", "PositionableHorizontalAwningUno"],
            &["deploy", "undeploy", "stop", "setDeployment"],
            &states,
        ),
        device(
            "io://1234-1234-1234/5",
            "Hall",
            ["RollerShutter", "PositionableRollerShutterUno"],
            &MOVES,
            &[
                ("core:ClosureState", json!(100)),
                ("core:OpenClosedState", json!("open")),
            ],
        ),
    ])
    .await?;
    assert_eq!(house.state("cover.terrace_awning"), "closed");
    assert_eq!(house.state("cover.hall"), "closed");
    house.stop().await
}

/// "Down" lets an awning out, and "up" brings it in.
#[tokio::test]
async fn an_awning_on_a_motor_nobody_knows_comes_in_when_it_closes() -> TestResult {
    let devices = vec![
        motor("rts://1234-1234-1234/1", "Balcony"),
        motor("rts://1234-1234-1234/2", "Drive"),
    ];
    let house = House::set_up(devices, |config| as_awning(config, "Balcony")).await?;
    for (service, id) in [
        ("cover.close_cover", "cover.balcony"),
        ("cover.open_cover", "cover.balcony"),
        ("cover.stop_cover", "cover.balcony"),
        // A gate is as before.
        ("cover.close_cover", "cover.drive"),
        ("cover.open_cover", "cover.drive"),
    ] {
        house.call(service, id, Value::Null).await?;
    }
    let commands = house.tahoma.commands();
    assert_eq!(commands, ["up", "down", "stop", "down", "up"]);
    house.stop().await
}

/// The box takes it for a shutter: everything about it is the other way round.
#[tokio::test]
async fn an_awning_that_the_box_calls_a_shutter_is_turned_round() -> TestResult {
    let url = "io://1234-1234-1234/5";
    let devices = vec![shutter(url, "Balcony")];
    let house = House::set_up(devices, |config| as_awning(config, "Balcony")).await?;
    let id = "cover.balcony";
    // A shutter that is all the way down is an awning that is all the way out.
    assert_eq!(house.state(id), "open");
    assert_eq!(house.attribute(id, "current_position"), json!(100));
    assert_eq!(house.attribute(id, "device_class"), json!("awning"));
    house.call("cover.close_cover", id, Value::Null).await?;
    house.until_state(id, "closed").await?;
    let to = json!({ "position": 30 });
    house.call("cover.set_cover_position", id, to).await?;
    house
        .until("it is a little out", || {
            house.attribute(id, "current_position") == json!(30)
        })
        .await?;
    let orders = house.tahoma.orders();
    let orders: Vec<_> = orders.iter().map(|one| (&*one.1, one.2.clone())).collect();
    assert_eq!(orders, [("open", json!([])), ("setClosure", json!([30]))]);
    house.stop().await
}

#[tokio::test]
async fn sensors_say_what_they_measure() -> TestResult {
    let rain = device(
        "io://1234-1234-1234/8",
        "Garden",
        ["RainSensor", "RainSensor"],
        &[],
        &[("core:RainState", json!("notDetected"))],
    );
    let sun = device(
        "io://1234-1234-1234/9",
        "South",
        ["LightSensor", "LuminanceSensor"],
        &[],
        &[
            ("core:LuminanceState", json!(12000)),
            ("core:SunEnergyState", Value::Null),
            ("core:BatteryState", json!("verylow")),
            ("core:DiscreteRSSILevelState", json!("good")),
        ],
    );
    // A part of the box itself is nothing for the home.
    let inside = device(
        "internal://1234-1234-1234/pod/0",
        "Box",
        ["Pod", "Pod"],
        &[],
        &[("core:BatteryState", json!("full"))],
    );
    let house = House::with(vec![wind(), rain, sun, inside]).await?;
    for (id, state, class, unit) in [
        (
            "sensor.roof_wind_speed",
            "2.5",
            json!("wind_speed"),
            json!("m/s"),
        ),
        (
            "sensor.roof_battery_level",
            "80",
            json!("battery"),
            json!("%"),
        ),
        (
            "sensor.roof_rssi_level",
            "63",
            json!("signal_strength"),
            json!("dB"),
        ),
        (
            "sensor.roof_sensor_defect",
            "no_defect",
            json!("enum"),
            Value::Null,
        ),
        ("binary_sensor.garden_rain", "off", Value::Null, Value::Null),
        (
            "sensor.south_luminance",
            "12000",
            json!("illuminance"),
            json!("lx"),
        ),
        (
            "sensor.south_sun_energy",
            "unknown",
            json!("power"),
            json!("W"),
        ),
        (
            "sensor.south_battery",
            "verylow",
            json!("enum"),
            Value::Null,
        ),
        (
            "sensor.south_discrete_rssi_level",
            "good",
            json!("enum"),
            Value::Null,
        ),
        ("sensor.box_battery", "", Value::Null, Value::Null),
    ] {
        assert_eq!(house.state(id), state, "{id}");
        assert_eq!(house.attribute(id, "device_class"), class, "{id}");
        assert_eq!(house.attribute(id, "unit_of_measurement"), unit, "{id}");
    }
    house
        .tahoma
        .says("io://1234-1234-1234/8", "core:RainState", "detected");
    house.until_state("binary_sensor.garden_rain", "on").await?;
    house.stop().await
}

/// A wind sensor that has died keeps what it said last, and that is no wind.
#[tokio::test]
async fn a_dead_sensor_measures_nothing() -> TestResult {
    let house = House::with(vec![wind()]).await?;
    house.tahoma.says(WIND, "core:SensorDefectState", "dead");
    house
        .until_state("sensor.roof_wind_speed", "unavailable")
        .await?;
    assert_eq!(house.state("sensor.roof_sensor_defect"), "dead");
    house
        .tahoma
        .says(WIND, "core:SensorDefectState", "noDefect");
    house.until_state("sensor.roof_wind_speed", "2.5").await?;
    house.stop().await
}

/// The box says so, or it says so wrongly and the state knows better.
#[tokio::test]
async fn a_device_that_cannot_be_reached_is_not_available() -> TestResult {
    let mut wrong = shutter("io://1234-1234-1234/5", "Bedroom");
    wrong["available"] = json!(false);
    if let Some(states) = wrong["states"].as_array_mut() {
        states.push(json!({ "name": "core:StatusState", "type": 3, "value": "available" }));
    }
    let house = House::with(vec![awning(), wrong]).await?;
    assert_eq!(house.state("cover.bedroom"), "closed");
    // What the state says is from before, and this is news.
    let url = "io://1234-1234-1234/5";
    let gone = json!({ "name": "DeviceUnavailableEvent", "deviceURL": url });
    house.tahoma.happens(&gone);
    house.until_state("cover.bedroom", "unavailable").await?;
    let event = |name: &str| json!({ "name": name, "deviceURL": AWNING });
    house.tahoma.happens(&event("DeviceUnavailableEvent"));
    let id = "cover.terrace_awning";
    house.until_state(id, "unavailable").await?;
    house.tahoma.happens(&event("DeviceAvailableEvent"));
    house.until_state(id, "open").await?;
    house.stop().await
}

/// One that is away when the home starts was not there a moment before either.
#[tokio::test]
async fn a_device_that_is_away_at_the_start_has_not_gone_away() -> TestResult {
    let mut away = awning();
    away["available"] = json!(false);
    let tahoma = Tahoma::start(vec![away, wind()]).await?;
    let folder = Scratch::new()?;
    let home = home_in(&folder)?;
    let states: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = states.clone();
    let _listening = home.bus().async_listen_dyn(
        "state_changed",
        Arc::new(move |event| {
            if event.data["entity_id"] == "cover.terrace_awning" {
                seen.lock().push(event.data["new_state"]["state"].clone());
            }
        }),
    );
    let somfy = Somfy::start(&config(&tahoma, &folder, quick())?, &home)?;
    until(&home, "it is known", || {
        crate::support::state(&home, "sensor.roof_wind_speed") == "2.5"
    })
    .await?;
    assert_eq!(*states.lock(), ["unavailable"]);
    within(somfy.stop()).await?;
    within(home.stop()).await??;
    Ok(())
}

#[tokio::test]
async fn devices_come_and_go() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    let url = "io://1234-1234-1234/5";
    house.tahoma.has(vec![awning(), shutter(url, "Bedroom")]);
    let created = json!({ "name": "DeviceCreatedEvent", "deviceURL": url });
    house.tahoma.happens(&created);
    house.until_state("cover.bedroom", "closed").await?;
    // Somebody has given it another name in the app.
    house.tahoma.has(vec![awning(), shutter(url, "Attic")]);
    house
        .tahoma
        .happens(&json!({ "name": "DeviceUpdatedEvent" }));
    house
        .until("it has its new name", || {
            house.attribute("cover.bedroom", "friendly_name") == json!("Attic")
        })
        .await?;
    house.tahoma.has(vec![awning()]);
    let removed = json!({ "name": "DeviceRemovedEvent", "deviceURL": url });
    house.tahoma.happens(&removed);
    house.until_state("cover.bedroom", "").await?;
    assert_eq!(house.home.entities().list().len(), 3);
    house.stop().await
}

/// A box that has not found all of its devices yet does not take them out of
/// the home: their names and rooms would be gone.
#[tokio::test]
async fn a_device_that_is_missing_stays_known() -> TestResult {
    let house = House::with(vec![awning(), wind()]).await?;
    house.tahoma.has(vec![wind()]);
    house
        .tahoma
        .happens(&json!({ "name": "DeviceUpdatedEvent" }));
    house
        .until_state("cover.terrace_awning", "unavailable")
        .await?;
    house.stop().await
}

#[tokio::test]
async fn a_device_has_the_name_the_household_wants() -> TestResult {
    let house = House::set_up(vec![awning()], |config| {
        let wish = Wish {
            name: Some("Big awning".to_owned()),
            ..Wish::default()
        };
        config.wishes = [("Terrace awning".to_owned(), wish)].into();
    })
    .await?;
    assert_eq!(house.state("cover.big_awning"), "open");
    assert_eq!(house.state("button.big_awning_my_position"), "unknown");
    let devices = house.home.devices().list();
    let names: Vec<_> = devices.into_iter().map(|device| device.name).collect();
    assert_eq!(names, [Some("Big awning".to_owned())]);
    house.stop().await
}
