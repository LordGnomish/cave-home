// SPDX-License-Identifier: Apache-2.0
//! What the home shows of a robot.

use super::flat::{
    ROBBIE, attributes, battery, capability, consumables, preset, robbie, someone, status, trouble,
    with,
};
use super::robot::{TestRobot, Wrong};
use super::support::{Changes, House, TestResult, pace, with_robot, within};
use crate::label::Lang;
use crate::valetudo::VacuumConfig;
use serde_json::{Value, json};
use std::time::Duration;

/// `list` as entity ids and states, in their order.
pub fn expect(house: &House, expected: &[(&str, &str)]) {
    let shown = house.shown();
    let shown: Vec<(&str, &str)> = shown.iter().map(|(id, state)| (&**id, &**state)).collect();
    assert_eq!(shown, expected);
}

#[tokio::test]
async fn a_robot_with_everything() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house
        .until_it_is("button.robbie_stop_drying_the_mop", "unknown")
        .await?;
    expect(
        &house,
        &[
            ("binary_sensor.robbie_change_dust_bag", "off"),
            ("binary_sensor.robbie_charging", "off"),
            ("binary_sensor.robbie_dust_bin_full", "off"),
            ("binary_sensor.robbie_mop_in_place", "on"),
            ("binary_sensor.robbie_on_its_dock", "on"),
            ("binary_sensor.robbie_refill_fresh_water", "unknown"),
            ("binary_sensor.robbie_water_tank_in_place", "off"),
            ("button.robbie_clean_bath", "unknown"),
            ("button.robbie_clean_cocuk_odasi", "unknown"),
            ("button.robbie_clean_hall", "unknown"),
            ("button.robbie_clean_kitchen", "unknown"),
            ("button.robbie_dry_the_mop", "unknown"),
            ("button.robbie_empty_the_dust_bin", "unknown"),
            ("button.robbie_filter_is_new", "unknown"),
            ("button.robbie_main_brush_is_new", "unknown"),
            ("button.robbie_stop_drying_the_mop", "unknown"),
            ("button.robbie_stop_washing_the_mop", "unknown"),
            ("button.robbie_wash_the_mop", "unknown"),
            ("select.robbie_cleaning_mode", "vacuum"),
            ("select.robbie_suction", "medium"),
            ("select.robbie_water", "low"),
            ("sensor.robbie_battery", "100"),
            ("sensor.robbie_cleaned_area", "18.4"),
            ("sensor.robbie_cleaning_time", "25"),
            ("sensor.robbie_dock", "idle"),
            ("sensor.robbie_filter", "93"),
            ("sensor.robbie_main_brush", "9000"),
            ("sensor.robbie_problem", "No problem"),
            ("switch.robbie_more_suction_on_carpets", "off"),
            ("switch.robbie_quiet_time", "on"),
            // 19:00 and 05:30 in UTC.
            ("time.robbie_quiet_from", "22:00:00"),
            ("time.robbie_quiet_until", "08:30:00"),
            ("vacuum.robbie", "docked"),
        ],
    );
    house.stop().await
}

#[tokio::test]
async fn the_attributes_are_those_of_home_assistant() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    // START, PAUSE, STOP, RETURN_HOME, LOCATE, FAN_SPEED, STATE and CLEAN_AREA.
    let features = 8192 + 4 + 8 + 16 + 512 + 32 + 4096 + 16384;
    assert_eq!(
        house.attributes("vacuum.robbie"),
        json!({
            "supported_features": features, "fan_speed": "medium",
            "fan_speed_list": ["low", "medium", "max"],
            "rooms": {"16": "Kitchen", "17": "Çocuk odası", "18": "Bath", "19": "Hall"},
        })
    );
    assert_eq!(
        house.attributes("sensor.robbie_battery"),
        json!({"device_class": "battery", "state_class": "measurement", "unit_of_measurement": "%"})
    );
    assert_eq!(
        house.attributes("sensor.robbie_main_brush"),
        json!({"device_class": "duration", "state_class": "measurement", "unit_of_measurement": "min"})
    );
    assert_eq!(
        house.attributes("select.robbie_cleaning_mode"),
        json!({"options": ["vacuum", "mop", "vacuum_and_mop"]})
    );
    assert_eq!(
        house.attributes("binary_sensor.robbie_change_dust_bag"),
        json!({"device_class": "problem", "reason": "ok"})
    );
    let devices = house.home.devices().list();
    let [device] = devices.as_slice() else {
        return Err(format!("one device, not {}", devices.len()).into());
    };
    assert_eq!(device.name.as_deref(), Some("Robbie"));
    assert_eq!(device.manufacturer.as_deref(), Some("Example"));
    assert_eq!(device.model.as_deref(), Some("X1"));
    assert_eq!(device.sw_version.as_deref(), Some("2026.12.0"));
    let id = ("valetudo".to_owned(), ROBBIE.to_owned());
    assert_eq!(device.identifiers.iter().collect::<Vec<_>>(), [&id]);
    house.stop().await
}

/// One that can start and stop, and says no more than that.
#[tokio::test]
async fn a_robot_has_what_its_capabilities_say_and_nothing_else() -> TestResult {
    let robot = TestRobot::start(someone("PlainBlueFox", "X9")).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.example_x9", "docked").await?;
    expect(
        &house,
        &[
            ("binary_sensor.example_x9_charging", "on"),
            ("binary_sensor.example_x9_dust_bin_full", "off"),
            ("binary_sensor.example_x9_on_its_dock", "on"),
            ("sensor.example_x9_battery", "80"),
            ("sensor.example_x9_problem", "No problem"),
            ("vacuum.example_x9", "docked"),
        ],
    );
    let features = 8192 + 4 + 8 + 16 + 4096;
    assert_eq!(
        house.attributes("vacuum.example_x9"),
        json!({"supported_features": features})
    );
    house.stop().await
}

#[tokio::test]
async fn changes_arrive_by_themselves() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let looks = robot.times("robot/state/attributes");
    let mut changes = Changes::of(&house.home);
    let mut repeated = Changes::repeated(&house.home);
    for (word, state) in [
        ("cleaning", "cleaning"),
        ("paused", "paused"),
        ("moving", "cleaning"),
        ("idle", "idle"),
        ("manual_control", "cleaning"),
        ("returning", "returning"),
        ("something_new", "unknown"),
        ("docked", "docked"),
    ] {
        robot.becomes(with(&attributes(), status(word))).await?;
        house.until_it_is("vacuum.robbie", state).await?;
        let on_dock = if word == "docked" { "on" } else { "off" };
        house
            .until_it_is("binary_sensor.robbie_on_its_dock", on_dock)
            .await?;
    }
    robot
        .becomes(with(&attributes(), battery(99, "charging")))
        .await?;
    house.until_it_is("sensor.robbie_battery", "99").await?;
    house
        .until_it_is("binary_sensor.robbie_charging", "on")
        .await?;
    robot
        .becomes(with(&attributes(), preset("fan_speed", "max")))
        .await?;
    house.until_it_is("select.robbie_suction", "max").await?;
    assert_eq!(house.attributes("vacuum.robbie")["fan_speed"], "max");
    // A value that nobody can choose is none of the choices.
    robot
        .becomes(with(&attributes(), preset("fan_speed", "custom")))
        .await?;
    house
        .until_it_is("select.robbie_suction", "unknown")
        .await?;

    // Nobody has asked for the state again, and each came once.
    assert_eq!(
        repeated.so_far("select.robbie_water"),
        <[&str; 0]>::default()
    );
    assert_eq!(robot.times("robot/state/attributes"), looks);
    assert_eq!(
        changes.so_far("vacuum.robbie"),
        [
            "cleaning",
            "paused",
            "cleaning",
            "idle",
            "cleaning",
            "returning",
            "unknown",
            "docked",
            "docked",
            "docked",
        ]
    );
    house.stop().await
}

#[tokio::test]
async fn what_is_wrong_is_said_in_plain_words() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let config = VacuumConfig {
        language: Lang::Tr,
        ..with_robot(&robot)?
    };
    let house = House::start(config)?;
    house
        .until_it_is("sensor.robbie_sorun", "Sorun yok")
        .await?;
    robot
        .becomes(with(&attributes(), trouble("Main brush jammed")))
        .await?;
    house.until_it_is("vacuum.robbie", "error").await?;
    let sentence = "Fırça sıkıştı. Lütfen fırçasını kurtarın.";
    house.until_it_is("sensor.robbie_sorun", sentence).await?;
    assert_eq!(house.attributes("vacuum.robbie")["error"], sentence);
    assert_eq!(
        house.attributes("sensor.robbie_sorun"),
        json!({"kind": "brush_stuck", "message": "Main brush jammed"})
    );
    robot
        .becomes(with(&attributes(), trouble("Dustbin full")))
        .await?;
    house
        .until_it_is("binary_sensor.robbie_toz_haznesi_dolu", "on")
        .await?;
    robot.becomes(attributes()).await?;
    house
        .until_it_is("sensor.robbie_sorun", "Sorun yok")
        .await?;
    house
        .until_it_is("binary_sensor.robbie_toz_haznesi_dolu", "off")
        .await?;
    assert_eq!(house.attributes("vacuum.robbie")["error"], Value::Null);
    house.stop().await
}

/// Some robots have no error for a full bin, and Valetudo notes it down.
#[tokio::test]
async fn what_it_only_says_when_asked_is_asked_when_its_status_changes() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house
        .until_it_is("sensor.robbie_main_brush", "9000")
        .await?;
    robot.answers(
        "events",
        json!([
            {"__class": "ConsumableDepletedValetudoEvent", "id": "a", "processed": false},
            {"__class": "DustBinFullValetudoEvent", "id": "b", "processed": false},
        ]),
    );
    robot.answers(
        &capability("ConsumableMonitoringCapability"),
        consumables(8975),
    );
    let statistics = json!([{"type": "area", "value": 9_950}, {"type": "time", "value": 59}]);
    robot.answers(&capability("CurrentStatisticsCapability"), statistics);
    robot
        .becomes(with(&attributes(), status("returning")))
        .await?;
    house
        .until_it_is("sensor.robbie_main_brush", "8975")
        .await?;
    house
        .until_it_is("sensor.robbie_cleaned_area", "1.0")
        .await?;
    house
        .until_it_is("sensor.robbie_cleaning_time", "0")
        .await?;
    house
        .until_it_is("binary_sensor.robbie_dust_bin_full", "on")
        .await?;
    let seen = json!([{"__class": "DustBinFullValetudoEvent", "id": "b", "processed": true}]);
    robot.answers("events", seen);
    robot.becomes(attributes()).await?;
    house
        .until_it_is("binary_sensor.robbie_dust_bin_full", "off")
        .await?;
    house.stop().await
}

#[tokio::test]
async fn it_is_asked_now_and_then_while_it_cleans() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    robot.answers(
        "robot/state/attributes",
        Value::Array(with(&attributes(), status("cleaning"))),
    );
    let often = crate::valetudo::link::Pace {
        ask_busy: Duration::from_millis(30),
        ..pace()
    };
    let house = House::start_at(with_robot(&robot)?, often)?;
    house.until_it_is("vacuum.robbie", "cleaning").await?;
    let statistics = json!([{"type": "area", "value": 250_000}]);
    robot.answers(&capability("CurrentStatisticsCapability"), statistics);
    house
        .until_it_is("sensor.robbie_cleaned_area", "25.0")
        .await?;
    // On its dock it is left alone, once the last questions are through.
    robot.becomes(attributes()).await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    within("an end of the questions", async {
        let mut asked = 0;
        while robot.times("events") != asked {
            asked = robot.times("events");
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    })
    .await?;
    house.stop().await
}

/// What cannot be read now is unknown, and the rest of the robot is there.
#[tokio::test]
async fn one_answer_that_fails_does_not_take_the_others_with_it() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let quiet = capability("DoNotDisturbCapability");
    robot.goes_wrong(&quiet, Wrong::Refuses(500, "no answer from the firmware"));
    robot.goes_wrong(
        &capability("ConsumableMonitoringCapability"),
        Wrong::Says("[{\"type\":"),
    );
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house
        .until_it_is("switch.robbie_quiet_time", "unknown")
        .await?;
    house
        .until_it_is("sensor.robbie_main_brush", "unknown")
        .await?;
    house
        .until_it_is("sensor.robbie_cleaned_area", "18.4")
        .await?;
    robot.works_again(&quiet);
    robot
        .becomes(with(&attributes(), status("cleaning")))
        .await?;
    house.until_it_is("switch.robbie_quiet_time", "on").await?;
    house.stop().await
}

/// The dust bin is taken out and put back in. The status is the same all the
/// time.
#[tokio::test]
async fn a_bin_that_was_emptied_is_seen_at_once() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let full = json!([{"__class": "DustBinFullValetudoEvent", "id": "b", "processed": false}]);
    robot.answers("events", full);
    let house = House::start(with_robot(&robot)?)?;
    let bin = "binary_sensor.robbie_dust_bin_full";
    house.until_it_is(bin, "on").await?;
    let stream = "robot/state/attributes/sse";
    let opened = robot.times(stream);
    robot.answers("events", json!([]));
    let out = json!({"__class": "AttachmentStateAttribute", "type": "dustbin", "attached": false});
    let out = with(&attributes(), out);
    robot.becomes(out.clone()).await?;
    house.until_it_is(bin, "off").await?;
    let full = json!([{"__class": "DustBinFullValetudoEvent", "id": "c", "processed": false}]);
    robot.answers("events", full);
    let bag = json!({"__class": "DockComponentStateAttribute", "type": "dustbag", "value": "full"});
    robot.becomes(with(&out, bag)).await?;
    house.until_it_is(bin, "on").await?;
    // A new connection would have asked for everything as well.
    assert_eq!(robot.times(stream), opened);
    house.stop().await
}

/// Some robots say midnight as the end of the day.
#[tokio::test]
async fn a_quiet_time_until_24_00() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    robot.answers(
        &capability("DoNotDisturbCapability"),
        json!({
            "enabled": true, "start": {"hour": 24, "minute": 0}, "end": {"hour": 5, "minute": 0},
        }),
    );
    let house = House::start(with_robot(&robot)?)?;
    house
        .until_it_is("time.robbie_quiet_from", "03:00:00")
        .await?;
    house.until_it_is("switch.robbie_quiet_time", "on").await?;
    house.stop().await
}
