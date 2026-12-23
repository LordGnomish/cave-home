// SPDX-License-Identifier: Apache-2.0
//! What somebody at home asks of a robot.

use super::flat::{attributes, capability, preset, robbie, someone, status, with};
use super::robot::{TestRobot, Wrong};
use super::support::{Changes, House, TestResult, impatient, with_robot};
use crate::valetudo::VacuumConfig;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Ask for each of `cases` (a service, an entity, more in the call), and see the
/// robot asked for what stands next to it (below which path, and the body).
async fn ask_for(cases: Vec<(&str, &str, Value, &str, Value)>) -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    for (service, entity_id, data, path, body) in cases {
        house.call(service, entity_id, data).await?;
        assert_eq!(robot.order().await?, (capability(path), body), "{service}");
    }
    assert_eq!(robot.orders_so_far(), []);
    house.stop().await
}

fn action(action: &str) -> Value {
    json!({"action": action})
}

#[tokio::test]
async fn the_robot_can_be_sent_and_called_back() -> TestResult {
    let basic = "BasicControlCapability";
    let robbie = "vacuum.robbie";
    let zone = json!({"zone": [[500, 500, 600, 650]], "repeats": 2});
    let points = json!({
        "pA": {"x": 500, "y": 500}, "pB": {"x": 600, "y": 500},
        "pC": {"x": 600, "y": 650}, "pD": {"x": 500, "y": 650},
    });
    let clean = json!({"action": "clean", "iterations": 2, "zones": [{"points": points}]});
    let go = json!({"action": "goto", "coordinates": {"x": 700, "y": 510}});
    ask_for(vec![
        ("vacuum.start", robbie, json!({}), basic, action("start")),
        ("vacuum.pause", robbie, json!({}), basic, action("pause")),
        ("vacuum.stop", robbie, json!({}), basic, action("stop")),
        (
            "vacuum.return_to_base",
            robbie,
            json!({}),
            basic,
            action("home"),
        ),
        (
            "vacuum.locate",
            robbie,
            json!({}),
            "LocateCapability",
            action("locate"),
        ),
        (
            "valetudo.clean_zone",
            robbie,
            zone,
            "ZoneCleaningCapability",
            clean,
        ),
        (
            "valetudo.go_to",
            robbie,
            json!({"x": 700, "y": "510"}),
            "GoToLocationCapability",
            go,
        ),
    ])
    .await
}

#[tokio::test]
async fn the_robot_can_be_told_how_to_clean() -> TestResult {
    let select = "select.select_option";
    let option = |option: &str| json!({"option": option});
    let name = |name: &str| json!({"name": name});
    let fan = "FanSpeedControlCapability/preset";
    ask_for(vec![
        (
            "vacuum.set_fan_speed",
            "vacuum.robbie",
            json!({"fan_speed": "max"}),
            fan,
            name("max"),
        ),
        (
            select,
            "select.robbie_suction",
            option("low"),
            fan,
            name("low"),
        ),
        (
            select,
            "select.robbie_water",
            option("high"),
            "WaterUsageControlCapability/preset",
            name("high"),
        ),
        (
            select,
            "select.robbie_cleaning_mode",
            option("mop"),
            "OperationModeControlCapability/preset",
            name("mop"),
        ),
        (
            "switch.turn_on",
            "switch.robbie_more_suction_on_carpets",
            json!({}),
            "CarpetModeControlCapability",
            action("enable"),
        ),
    ])
    .await
}

#[tokio::test]
async fn the_robot_and_its_dock_have_buttons() -> TestResult {
    let wash = "MopDockCleanManualTriggerCapability";
    let dry = "MopDockDryManualTriggerCapability";
    let brush = "ConsumableMonitoringCapability/brush/main";
    let empty = "AutoEmptyDockManualTriggerCapability";
    let buttons = [
        ("button.robbie_main_brush_is_new", brush, "reset"),
        ("button.robbie_empty_the_dust_bin", empty, "trigger"),
        ("button.robbie_wash_the_mop", wash, "start"),
        ("button.robbie_stop_washing_the_mop", wash, "stop"),
        ("button.robbie_dry_the_mop", dry, "start"),
        ("button.robbie_stop_drying_the_mop", dry, "stop"),
    ];
    let cases =
        buttons.map(|(button, path, word)| ("button.press", button, json!({}), path, action(word)));
    ask_for(cases.into()).await
}

/// The robot is asked, and is as it was until it says something else.
#[tokio::test]
async fn a_command_changes_nothing_until_the_robot_says_so() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let mut changes = Changes::of(&house.home);
    house
        .call("vacuum.start", "vacuum.robbie", json!({}))
        .await?;
    let option = json!({"option": "max"});
    house
        .call("select.select_option", "select.robbie_suction", option)
        .await?;
    robot.order().await?;
    robot.order().await?;
    assert_eq!(house.state("vacuum.robbie").as_deref(), Some("docked"));
    assert_eq!(
        house.state("select.robbie_suction").as_deref(),
        Some("medium")
    );
    assert_eq!(changes.so_far("vacuum.robbie"), <[&str; 0]>::default());
    let cleaning = with(&attributes(), status("cleaning"));
    robot
        .becomes(with(&cleaning, preset("fan_speed", "max")))
        .await?;
    house.until_it_is("vacuum.robbie", "cleaning").await?;
    house.until_it_is("select.robbie_suction", "max").await?;
    house.stop().await
}

#[tokio::test]
async fn whoever_asks_hears_that_it_has_not_worked() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start_at(with_robot(&robot)?, impatient())?;
    // It is called when its connection is there; with so little patience that
    // may be another one than the one before.
    let control = capability("BasicControlCapability");
    for (wrong, expected) in [
        (
            Wrong::Refuses(500, "The robot is charging"),
            "the robot vacuum has not done it: The robot is charging",
        ),
        (Wrong::Refuses(400, ""), "the robot vacuum has not done it"),
        (Wrong::IsSilent, "the robot vacuum does not answer"),
        (Wrong::IsNoRobot, "the robot vacuum does not answer"),
    ] {
        robot.goes_wrong(&control, wrong);
        house
            .until("the robot is there", |house| {
                house
                    .state("vacuum.robbie")
                    .is_some_and(|state| state == "docked")
            })
            .await?;
        let error = house
            .refusal("vacuum.start", "vacuum.robbie", json!({}))
            .await?;
        assert!(error.contains(expected), "{error}");
    }
    house.stop().await
}

#[tokio::test]
async fn what_a_robot_cannot_do_is_refused_before_it_is_asked() -> TestResult {
    let mut robot = TestRobot::start(someone("PlainBlueFox", "X9")).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.example_x9", "docked").await?;
    let rooms = json!({"rooms": ["Kitchen"]});
    for (service, data) in [
        ("vacuum.locate", json!({})),
        ("vacuum.clean_spot", json!({})),
        ("vacuum.set_fan_speed", json!({"fan_speed": "max"})),
        ("vacuum.clean_area", json!({"cleaning_area_id": "kitchen"})),
        ("valetudo.clean_rooms", rooms),
        ("valetudo.clean_zone", json!({"zone": [0, 0, 100, 100]})),
        ("valetudo.go_to", json!({"x": 1, "y": 2})),
    ] {
        house.refusal(service, "vacuum.example_x9", data).await?;
    }
    assert_eq!(robot.orders_so_far(), []);
    house.stop().await
}

/// A call for a room of the home is for those in it that can do it.
#[tokio::test]
async fn a_robot_that_knows_no_rooms_is_left_out_of_a_call_for_all() -> TestResult {
    let mut robot = TestRobot::start(someone("PlainBlueFox", "X9")).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.example_x9", "docked").await?;
    let hall = house.home.areas().create("Hall")?;
    let areas = house.home.entities();
    areas.set_area("vacuum.example_x9", Some(&hall.id))?;
    let data = json!({"area_id": hall.id, "cleaning_area_id": hall.id});
    let services = house.home.services();
    services
        .call("vacuum", "clean_area", Some(data), None, false)
        .await?;
    assert_eq!(robot.orders_so_far(), []);
    house.stop().await
}

#[tokio::test]
async fn a_word_the_robot_does_not_know_is_refused() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let speed = json!({"fan_speed": "warp"});
    let error = house
        .refusal("vacuum.set_fan_speed", "vacuum.robbie", speed)
        .await?;
    assert!(
        error.contains("takes `low`, `medium`, `max` for `fan_speed`"),
        "{error}"
    );
    for (service, data) in [
        ("valetudo.clean_rooms", json!({"rooms": []})),
        (
            "valetudo.clean_rooms",
            json!({"rooms": ["Kitchen"], "repeats": 0}),
        ),
        (
            "valetudo.clean_rooms",
            json!({"rooms": ["Kitchen"], "repeats": 4}),
        ),
        ("valetudo.clean_rooms", json!({"rooms": ["Garage"]})),
        ("valetudo.clean_rooms", json!({"rooms": [{"a": 1}]})),
        ("valetudo.clean_zone", json!({"zone": [0, 0, 0, 100]})),
        ("valetudo.clean_zone", json!({"zone": [0, 0, 100]})),
        (
            "valetudo.clean_zone",
            json!({"zone": [0, 0, 100, 5_000_000_000_i64]}),
        ),
        ("valetudo.go_to", json!({"x": 1})),
        ("valetudo.go_to", json!({"x": 1, "y": 9_999_999})),
        ("vacuum.clean_area", json!({})),
    ] {
        house.refusal(service, "vacuum.robbie", data).await?;
    }
    assert_eq!(robot.orders_so_far(), []);
    house.stop().await
}

#[tokio::test]
async fn rooms_by_the_names_on_the_map() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let path = capability("MapSegmentationCapability");
    let rooms = json!({"rooms": ["hall", "çocuk odası"], "repeats": 3, "in_order": true});
    house
        .call("valetudo.clean_rooms", "vacuum.robbie", rooms)
        .await?;
    let body = json!({
        "action": "start_segment_action", "segment_ids": ["19", "17"], "iterations": 3,
        "customOrder": true,
    });
    assert_eq!(robot.order().await?, (path.clone(), body));
    let rooms = json!({"rooms": 18});
    house
        .call("valetudo.clean_rooms", "vacuum.robbie", rooms)
        .await?;
    let body = json!({
        "action": "start_segment_action", "segment_ids": ["18"], "iterations": 1,
    });
    assert_eq!(robot.order().await?, (path, body));

    // This one goes its own way.
    let about = json!({"iterationCount": {"min": 1, "max": 1}, "customOrderSupport": false});
    robot.answers(&capability("MapSegmentationCapability/properties"), about);
    robot.hangs_up();
    house.until_it_is("vacuum.robbie", "unavailable").await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    for (more, expected) in [
        (
            json!({"in_order": true}),
            "chooses the order of the rooms by itself",
        ),
        (json!({"repeats": 2}), "at most 1 times in one go"),
    ] {
        let mut data = json!({"rooms": "Bath"});
        for (name, value) in more.as_object().into_iter().flatten() {
            data[name] = value.clone();
        }
        let error = house
            .refusal("valetudo.clean_rooms", "vacuum.robbie", data)
            .await?;
        assert!(error.contains(expected), "{error}");
    }
    assert_eq!(robot.orders_so_far(), []);
    house.stop().await
}

/// `vacuum.clean_area` of Home Assistant names the rooms of the home.
#[tokio::test]
async fn rooms_of_the_home() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let upstairs = VacuumConfig {
        rooms: BTreeMap::from([(
            "upstairs".to_owned(),
            vec!["Bath".to_owned(), "17".to_owned()],
        )]),
        ..with_robot(&robot)?
    };
    let house = House::start(upstairs)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let kitchen = house.home.areas().create("KITCHEN")?;
    house.home.areas().create("Upstairs")?;
    let garage = house.home.areas().create("Garage")?;
    let ids = |order: (String, Value)| order.1["segment_ids"].clone();

    let data = json!({"cleaning_area_id": kitchen.id});
    house
        .call("vacuum.clean_area", "vacuum.robbie", data)
        .await?;
    assert_eq!(ids(robot.order().await?), json!(["16"]));
    let data = json!({"cleaning_area_id": ["upstairs", kitchen.id]});
    house
        .call("vacuum.clean_area", "vacuum.robbie", data)
        .await?;
    assert_eq!(ids(robot.order().await?), json!(["18", "17", "16"]));

    // What there is, is cleaned, and the rest is said.
    let data = json!({"cleaning_area_id": [garage.id, kitchen.id, "moon"]});
    let error = house
        .refusal("vacuum.clean_area", "vacuum.robbie", data)
        .await?;
    assert!(
        error.contains("no robot vacuum knows the room `garage`, `moon`"),
        "{error}"
    );
    assert_eq!(ids(robot.order().await?), json!(["16"]));
    assert_eq!(robot.orders_so_far(), []);
    house.stop().await
}

/// The robot has one plan for its quiet time: whoever changes the beginning
/// leaves the end.
#[tokio::test]
async fn the_quiet_time_is_changed_piece_by_piece() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("switch.robbie_quiet_time", "on").await?;
    let path = capability("DoNotDisturbCapability");
    // Somebody has changed it on the page of the robot meanwhile.
    let plan = |is_on: bool, from: (u8, u8), until: (u8, u8)| {
        let time = |(hour, minute): (u8, u8)| json!({"hour": hour, "minute": minute});
        json!({"enabled": is_on, "start": time(from), "end": time(until)})
    };
    robot.answers(&path, plan(true, (20, 15), (5, 30)));
    house
        .call("switch.turn_off", "switch.robbie_quiet_time", json!({}))
        .await?;
    let expected = plan(false, (20, 15), (5, 30));
    assert_eq!(robot.order().await?, (path.clone(), expected.clone()));
    // It is asked again after that, because there is no event for it.
    robot.answers(&path, expected);
    house
        .call("switch.turn_off", "switch.robbie_quiet_time", json!({}))
        .await?;
    robot.order().await?;
    house.until_it_is("switch.robbie_quiet_time", "off").await?;
    house
        .until_it_is("time.robbie_quiet_from", "23:15:00")
        .await?;

    // Half past one at night in Istanbul is the evening before in UTC.
    let data = json!({"time": "01:30"});
    house
        .call("time.set_value", "time.robbie_quiet_from", data)
        .await?;
    let expected = plan(false, (22, 30), (5, 30));
    assert_eq!(robot.order().await?, (path.clone(), expected));
    let data = json!({"time": "09:05:59"});
    house
        .call("time.set_value", "time.robbie_quiet_until", data)
        .await?;
    let expected = plan(false, (20, 15), (6, 5));
    assert_eq!(robot.order().await?, (path, expected));
    house.stop().await
}

#[tokio::test]
async fn a_new_brush_is_seen_at_once() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house
        .until_it_is("sensor.robbie_main_brush", "9000")
        .await?;
    robot.answers(
        &capability("ConsumableMonitoringCapability"),
        super::flat::consumables(18_000),
    );
    house
        .call("button.press", "button.robbie_main_brush_is_new", json!({}))
        .await?;
    robot.order().await?;
    house
        .until_it_is("sensor.robbie_main_brush", "18000")
        .await?;
    house.stop().await
}
