// SPDX-License-Identifier: Apache-2.0
//! What the newest Home Assistant and `pyoverkiz` know of a box, and those before
//! did not.

use crate::devices::{AWNING, WIND, awning, device, shutter, wind};
use crate::support::{House, TestError, TestResult, call, within};
use crate::tahoma::Obeys;
use cave_home_cover::somfy::Wish;
use serde_json::{Value, json};
use std::time::Duration;

const GATE: &str = "rts://1234-1234-1234/4";

fn one_button() -> Value {
    device(GATE, "Drive", ["Gate", "OpenCloseGate4T"], &["cycle"], &[])
}

async fn with_one_button(pause: Duration) -> Result<House, TestError> {
    House::set_up(vec![one_button()], |config| {
        let wish = Wish {
            one_button: true,
            ..Wish::default()
        };
        config.wishes.insert("Drive".to_owned(), wish);
        config.pace.one_button = pause;
    })
    .await
}

/// One button opens it, stops it and closes it, and nobody knows which comes
/// next.
#[tokio::test]
async fn a_gate_with_one_button_is_not_moved_without_a_word_of_the_household() -> TestResult {
    let house = House::with(vec![one_button()]).await?;
    let id = "cover.drive";
    assert_eq!(house.state(id), "unknown");
    assert_eq!(house.attribute(id, "device_class"), json!("gate"));
    assert_eq!(house.attribute(id, "supported_features"), json!(0));
    for service in ["cover.open_cover", "cover.close_cover", "cover.toggle"] {
        let said = house.refused(service, id).await?;
        assert!(said.contains("cannot do that"), "{said}");
    }
    assert_eq!(house.tahoma.orders(), []);
    house.stop().await
}

/// A second press would stop it half way.
#[tokio::test]
async fn a_gate_with_one_button_is_pressed_once() -> TestResult {
    let house = with_one_button(Duration::from_secs(3600)).await?;
    let id = "cover.drive";
    assert_eq!(house.attribute(id, "supported_features"), json!(11));
    house.call("cover.close_cover", id, Value::Null).await?;
    let said = house.refused("cover.close_cover", id).await?;
    assert!(said.contains("may still move"), "{said}");
    assert_eq!(house.tahoma.commands(), ["cycle"]);
    // It says nothing, so nobody knows.
    assert_eq!(house.state(id), "unknown");
    house.stop().await
}

#[tokio::test]
async fn a_gate_with_one_button_can_be_pressed_again_later() -> TestResult {
    let house = with_one_button(Duration::from_millis(50)).await?;
    let id = "cover.drive";
    house.call("cover.close_cover", id, Value::Null).await?;
    tokio::time::sleep(Duration::from_millis(60)).await;
    house.call("cover.open_cover", id, Value::Null).await?;
    assert_eq!(house.tahoma.commands(), ["cycle", "cycle"]);
    house.stop().await
}

/// The box was busy, and the gate moves from the moment it has taken the press.
#[tokio::test]
async fn a_press_counts_from_the_moment_the_box_has_taken_it() -> TestResult {
    let house = with_one_button(Duration::from_millis(1500)).await?;
    let id = "cover.drive";
    house.tahoma.behave(|manners| {
        manners.slow = Some(("exec/apply", Duration::from_secs(1)));
    });
    house.call("cover.open_cover", id, Value::Null).await?;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let said = house.refused("cover.open_cover", id).await?;
    assert!(said.contains("may still move"), "{said}");
    assert_eq!(house.tahoma.commands(), ["cycle"]);
    house.stop().await
}

/// Somebody sees that something is in the way. The button stops the gate while
/// it moves, and would move it while it stands still.
#[tokio::test]
async fn a_gate_with_one_button_can_be_stopped_while_it_moves() -> TestResult {
    let house = with_one_button(Duration::from_secs(3600)).await?;
    let id = "cover.drive";
    house.call("cover.stop_cover", id, Value::Null).await?;
    assert_eq!(house.tahoma.orders(), []);
    house.call("cover.close_cover", id, Value::Null).await?;
    for _ in 0..2 {
        house.call("cover.stop_cover", id, Value::Null).await?;
        assert_eq!(house.tahoma.commands(), ["cycle", "cycle"]);
    }
    // It stands still, so it can be moved again.
    house.call("cover.open_cover", id, Value::Null).await?;
    assert_eq!(house.tahoma.commands(), ["cycle", "cycle", "cycle"]);
    house.stop().await?;

    let house = with_one_button(Duration::from_millis(50)).await?;
    house.call("cover.close_cover", id, Value::Null).await?;
    tokio::time::sleep(Duration::from_millis(60)).await;
    house.call("cover.stop_cover", id, Value::Null).await?;
    assert_eq!(house.tahoma.commands(), ["cycle"]);
    house.stop().await
}

/// The box is still busy, so the gate has not moved, and a press would move it.
#[tokio::test]
async fn a_stop_before_the_press_has_gone_out_takes_it_back() -> TestResult {
    let house = House::set_up(vec![one_button()], |config| {
        let wish = Wish {
            one_button: true,
            ..Wish::default()
        };
        config.wishes.insert("Drive".to_owned(), wish);
        // The stop comes while the press waits to be tried again.
        config.pace.busy_pause = Duration::from_secs(1);
    })
    .await?;
    let id = "cover.drive";
    house.tahoma.behave(|manners| manners.busy_orders = 1);
    let home = house.home.clone();
    let press = tokio::spawn(async move { call(&home, "cover.open_cover", id, Value::Null).await });
    house
        .until("it was tried", || house.tahoma.asked("exec/apply") > 0)
        .await?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    within(press).await???;
    house.until_heard().await?;
    assert_eq!(house.tahoma.orders(), []);
    house.stop().await
}

/// Somebody has pressed it in the app a moment ago.
#[tokio::test]
async fn a_gate_that_somebody_else_has_moved_is_left_alone_for_a_while() -> TestResult {
    let house = with_one_button(Duration::from_secs(3600)).await?;
    house.tahoma.happens(&json!({
        "name": "ExecutionRegisteredEvent", "execId": "other",
        "actions": [{ "deviceURL": GATE, "commands": [{ "name": "cycle" }] }],
    }));
    house.until_heard().await?;
    let said = house.refused("cover.close_cover", "cover.drive").await?;
    assert!(said.contains("may still move"), "{said}");
    assert_eq!(house.tahoma.orders(), []);
    house.stop().await
}

/// The box had no time for it, so the gate stands still.
#[tokio::test]
async fn a_press_that_was_refused_does_not_count() -> TestResult {
    let house = with_one_button(Duration::from_secs(3600)).await?;
    house.tahoma.behave(|manners| manners.busy_orders = 5);
    house.refused("cover.open_cover", "cover.drive").await?;
    house
        .call("cover.open_cover", "cover.drive", Value::Null)
        .await?;
    assert_eq!(house.tahoma.commands(), ["cycle"]);
    house.stop().await
}

/// Several numbers for one kind of position: the one that does most is it.
#[tokio::test]
async fn saved_positions_have_a_button_each() -> TestResult {
    let mut blind = device(
        "ogp://1234-1234-1234/3",
        "Study",
        ["VenetianBlind", "DynamicVenetianBlind"],
        &["open", "close", "goToAlias"],
        &[("core:ClosureState", json!(0))],
    );
    blind["attributes"] = json!([{ "name": "core:SupportedAliases", "type": 10, "value": [
        { "id": "1", "type": "favorite1", "features": ["openClosePosition"] },
        { "id": "6", "type": "favorite1", "features": ["tiltPosition", "openClosePosition"] },
        { "id": "9", "type": "favorite1", "features": ["openClosePosition"] },
        { "id": "55299", "type": "ventilation", "features": ["openClosePosition"] },
        { "id": "7", "type": "party", "features": [] },
        { "type": "nothing" },
    ]}]);
    let house = House::with(vec![blind]).await?;
    for id in [
        "button.study_my_position",
        "button.study_ventilation_position",
        "button.study_party_position",
    ] {
        house.call("button.press", id, Value::Null).await?;
        house
            .until("it says when", || house.state(id).starts_with("20"))
            .await?;
    }
    let parameters: Vec<_> = house.tahoma.orders().into_iter().map(|one| one.2).collect();
    assert_eq!(parameters, [json!(["6"]), json!(["55299"]), json!(["7"])]);
    house.stop().await
}

/// A blind that only turns its slats. Up and down both close them.
#[tokio::test]
async fn a_blind_that_only_turns_opens_with_its_saved_position() -> TestResult {
    let house = House::with(vec![device(
        "rts://1234-1234-1234/3",
        "Study",
        ["VenetianBlind", "TiltOnlyVenetianBlind"],
        &[
            "open",
            "close",
            "stop",
            "my",
            "tiltPositive",
            "tiltNegative",
        ],
        &[],
    )])
    .await?;
    let id = "cover.study";
    house.call("cover.open_cover_tilt", id, Value::Null).await?;
    house
        .call("cover.close_cover_tilt", id, Value::Null)
        .await?;
    house
        .call(
            "button.press",
            "button.study_open_tilt_one_step",
            Value::Null,
        )
        .await?;
    let orders = house.tahoma.orders();
    let orders: Vec<_> = orders.iter().map(|one| (&*one.1, one.2.clone())).collect();
    let nothing = json!([]);
    assert_eq!(
        orders,
        [
            ("my", nothing.clone()),
            ("close", nothing),
            ("tiltPositive", json!([5]))
        ]
    );
    house.stop().await
}

/// Its flaps are open at 60 of 100: at 100 they are turned to the other side.
#[tokio::test]
async fn the_flaps_of_a_pergola_open_to_where_they_are_open() -> TestResult {
    let house = House::with(vec![device(
        "io://1234-1234-1234/3",
        "Patio",
        ["Pergola", "BioclimaticPergola"],
        &["openSlats", "closeSlats", "setOrientation", "stop"],
        &[
            ("core:SlatsOpenClosedState", json!("closed")),
            ("core:SlateOrientationState", json!(100)),
        ],
    )])
    .await?;
    let id = "cover.patio";
    assert_eq!(house.state(id), "closed");
    house.call("cover.open_cover_tilt", id, Value::Null).await?;
    let (_, command, parameters) = house.tahoma.orders().remove(0);
    assert_eq!((&*command, parameters), ("setOrientation", json!([40])));
    house.stop().await
}

#[tokio::test]
async fn a_position_and_slats_have_a_service_of_their_own() -> TestResult {
    let kind = ["ExteriorVenetianBlind", "DynamicExteriorVenetianBlind"];
    let states = [
        ("core:ClosureState", json!(0)),
        ("core:SlateOrientationState", json!(0)),
    ];
    let commands = ["setClosure", "setOrientation", "setClosureAndOrientation"];
    let house = House::with(vec![
        device("io://1234-1234-1234/3", "Study", kind, &commands, &states),
        device(
            "io://1234-1234-1234/4",
            "Hall",
            kind,
            &commands[..2],
            &states,
        ),
    ])
    .await?;
    let service = "overkiz.set_cover_position_and_tilt";
    let to = json!({ "position": 20, "tilt_position": 70 });
    house.call(service, "cover.study", to.clone()).await?;
    let (_, command, parameters) = house.tahoma.orders().remove(0);
    let expected = ("setClosureAndOrientation", json!([80, 30]));
    assert_eq!((&*command, parameters), expected);
    let refused = house.call(service, "cover.hall", to).await;
    let said = refused.err().ok_or("it was taken")?.to_string();
    assert!(said.contains("at once"), "{said}");
    house.stop().await
}

/// The box says that it has lost the other box behind it, and keeps saying what
/// it knew last of the devices there.
#[tokio::test]
async fn devices_behind_a_box_that_is_down_are_not_available() -> TestResult {
    let other = "io://9999-1234-1234/1";
    let house = House::with(vec![awning(), shutter(other, "Shed")]).await?;
    let event = |name: &str| json!({ "name": name, "gatewayId": "9999-1234-1234" });
    house.tahoma.happens(&event("GatewayDownEvent"));
    house.until_state("cover.shed", "unavailable").await?;
    assert_eq!(house.state("cover.terrace_awning"), "open");
    house.tahoma.happens(&event("GatewayAliveEvent"));
    house.until_state("cover.shed", "closed").await?;
    house.tahoma.happens(&event("GatewayDownEvent"));
    house.until_state("cover.shed", "unavailable").await?;
    // Whoever says something is there.
    house.tahoma.says(other, "core:ClosureState", 0);
    house.tahoma.says(other, "core:OpenClosedState", "open");
    house.until_state("cover.shed", "open").await?;
    house.stop().await
}

/// A box that has started anew announces everything it has once more, and
/// describes it only half.
#[tokio::test]
async fn a_known_device_that_is_announced_again_is_no_news() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    let mut half = awning();
    half["label"] = json!("IO (1234)");
    house.tahoma.has(vec![half]);
    let event = json!({ "name": "DeviceCreatedEvent", "deviceURL": AWNING });
    let before = house.tahoma.asked("setup");
    house.tahoma.happens(&event);
    house.until_heard().await?;
    assert_eq!(house.tahoma.asked("setup"), before);
    let name = house.attribute("cover.terrace_awning", "friendly_name");
    assert_eq!(name, json!("Terrace awning"));
    house.stop().await
}

/// After such a start somebody looks again a little later, when the box knows
/// everything.
#[tokio::test]
async fn a_box_that_has_started_anew_is_looked_at_twice() -> TestResult {
    let house = House::set_up(vec![awning()], |config| {
        config.pace.settle = Duration::from_millis(100);
    })
    .await?;
    let mut half = awning();
    half["label"] = json!("IO (1234)");
    house.tahoma.has(vec![half]);
    house.tahoma.forgets_listeners();
    let is_called =
        |name: &str| house.attribute("cover.terrace_awning", "friendly_name") == json!(name);
    house
        .until("it is half known", || is_called("IO (1234)"))
        .await?;
    house.tahoma.has(vec![awning()]);
    house
        .until("it is known", || is_called("Terrace awning"))
        .await?;
    house.stop().await
}

/// Somebody opens it in the app.
#[tokio::test]
async fn what_others_have_the_box_do_is_shown() -> TestResult {
    let house = House::with(vec![awning()]).await?;
    let id = "cover.terrace_awning";
    house.tahoma.happens(&json!({
        "name": "ExecutionRegisteredEvent", "execId": "other",
        "actions": [{ "deviceURL": AWNING, "commands": [{ "name": "deploy" }] }],
    }));
    house.until_state(id, "opening").await?;
    house.tahoma.happens(&json!({
        "name": "ExecutionStateChangedEvent", "execId": "other", "newState": "COMPLETED",
    }));
    house.until_state(id, "open").await?;
    // An order of the home goes before it.
    house.tahoma.behave(|manners| manners.obeys = Obeys::Starts);
    house.call("cover.close_cover", id, Value::Null).await?;
    house.until_state(id, "closing").await?;
    house.stop().await
}

/// "All down" in the app is one order for several devices.
#[tokio::test]
async fn one_order_of_others_can_be_for_several_devices() -> TestResult {
    let urls = ["io://1234-1234-1234/6", "io://1234-1234-1234/7"];
    let house = House::with(vec![shutter(urls[0], "Left"), shutter(urls[1], "Right")]).await?;
    let action = |url: &str| json!({ "deviceURL": url, "commands": [{ "name": "open" }] });
    house.tahoma.happens(&json!({
        "name": "ExecutionRegisteredEvent", "execId": "other", "actions": urls.map(action),
    }));
    for id in ["cover.left", "cover.right"] {
        house.until_state(id, "opening").await?;
    }
    house.tahoma.happens(&json!({
        "name": "ExecutionStateChangedEvent", "execId": "other", "newState": "COMPLETED",
    }));
    for id in ["cover.left", "cover.right"] {
        house.until_state(id, "closed").await?;
    }
    house.stop().await
}

#[tokio::test]
async fn contacts_and_batteries_say_what_they_know() -> TestResult {
    let contact = device(
        "io://1234-1234-1234/8",
        "Pantry",
        ["ContactSensor", "IntrusionEventSensor"],
        &[],
        &[
            ("core:OpenClosedState", json!("open")),
            ("core:TiltedState", json!(false)),
        ],
    );
    let smoke = device(
        "io://1234-1234-1234/9",
        "Attic",
        ["SmokeSensor", "SmokeSensor"],
        &[],
        &[
            ("io:MaintenanceRadioPartBatteryState", json!("normal")),
            ("io:MaintenanceSensorPartBatteryState", json!("absence")),
            ("core:ErrorCodeState", json!("E12")),
        ],
    );
    let house = House::with(vec![contact, smoke, awning()]).await?;
    for (id, state, class) in [
        ("binary_sensor.pantry", "on", json!("window")),
        ("binary_sensor.pantry_tilt", "off", Value::Null),
        ("sensor.attic_radio_battery", "normal", json!("enum")),
        ("sensor.attic_sensor_battery", "absence", json!("enum")),
        ("sensor.attic_error_code", "E12", Value::Null),
        // An awning says "open" as well, and is no window.
        ("binary_sensor.terrace_awning", "", Value::Null),
    ] {
        assert_eq!(house.state(id), state, "{id}");
        assert_eq!(house.attribute(id, "device_class"), class, "{id}");
    }
    house.stop().await
}

/// While the position is none, nobody can tell which way it goes.
#[tokio::test]
async fn a_motor_without_a_position_does_not_say_which_way_it_goes() -> TestResult {
    let url = "io://1234-1234-1234/5";
    let mut hall = shutter(url, "Hall");
    hall["states"] = json!([
        { "name": "core:ClosureState", "type": 1, "value": 124 },
        { "name": "core:TargetClosureState", "type": 1, "value": 20 },
        { "name": "core:MovingState", "type": 6, "value": true },
    ]);
    let house = House::with(vec![hall, wind()]).await?;
    assert_eq!(house.state("cover.hall"), "open");
    house.tahoma.says(url, "core:ClosureState", 90);
    house.until_state("cover.hall", "opening").await?;
    house.tahoma.says(WIND, "core:WindSpeedState", 1);
    house.stop().await
}
