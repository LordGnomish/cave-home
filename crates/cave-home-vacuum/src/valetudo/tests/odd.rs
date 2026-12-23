// SPDX-License-Identifier: Apache-2.0
//! Answers and events that are slow, broken, too long, or of something else.

use super::flat::{attributes, robbie, status, with};
use super::robot::{TestRobot, Wrong};
use super::support::{House, TestResult, impatient, with_robot};
use crate::valetudo::Status;
use crate::valetudo::http::LONGEST_ANSWER;
use serde_json::json;
use std::time::Duration;

/// Without these answers nobody knows who the robot is or how it is. As soon as
/// they come, it is there.
#[tokio::test]
async fn a_robot_that_does_not_answer_well_is_not_there_yet() -> TestResult {
    for (path, wrong, status) in [
        ("valetudo", Wrong::Refuses(500, "starting"), Status::Unclear),
        (
            "valetudo",
            Wrong::Says("{\"systemId\": \"a/b\"}"),
            Status::SomethingElse,
        ),
        (
            "valetudo",
            Wrong::Says("{\"systemId\": \"\"}"),
            Status::SomethingElse,
        ),
        ("valetudo", Wrong::IsNoRobot, Status::SomethingElse),
        ("robot", Wrong::Says("<html>"), Status::Unclear),
        ("robot/capabilities", Wrong::BreaksOff, Status::Away),
        ("robot/capabilities", Wrong::Says("{}"), Status::Unclear),
        ("robot/state/attributes", Wrong::IsEndless, Status::Unclear),
        ("robot/state/attributes", Wrong::IsSilent, Status::Away),
        (
            "robot/state/attributes/sse",
            Wrong::Says("[]"),
            Status::SomethingElse,
        ),
        (
            "robot/state/attributes/sse",
            Wrong::Refuses(404, "?"),
            Status::Unclear,
        ),
    ] {
        let robot = TestRobot::start(robbie()).await?;
        robot.goes_wrong(path, wrong.clone());
        let pace = match wrong {
            Wrong::IsSilent => impatient(),
            _ => super::support::pace(),
        };
        let house = House::start_at(with_robot(&robot)?, pace)?;
        house
            .until_status(status)
            .await
            .map_err(|error| format!("{path} {wrong:?}: {error}"))?;
        assert_eq!(house.shown(), [], "{path} {wrong:?}");
        robot.works_again(path);
        house.until_it_is("vacuum.robbie", "docked").await?;
        house.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_slow_robot_is_there_after_a_while() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    for path in ["valetudo", "robot", "robot/capabilities", "events"] {
        robot.goes_wrong(path, Wrong::IsSlow(Duration::from_millis(100)));
    }
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.stop().await
}

#[tokio::test]
async fn an_event_that_is_none_is_passed_over() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let stream = "robot/state/attributes/sse";
    let long = format!("data: [{}]\n\n", " ".repeat(LONGEST_ANSWER + 10));
    for text in [
        "\n\n\n",
        "event: StateAttributesUpdated\ndata: {\"no\": \"list\"}\n\n",
        "data: [1, 2\n\n",
        "data:\n\n",
        &long,
        "\u{0}\u{1}\n: sse-keep-alive\n",
    ] {
        robot.says(stream, text.as_bytes()).await?;
    }
    let opened = robot.times(stream);
    robot
        .becomes(with(&attributes(), status("cleaning")))
        .await?;
    house.until_it_is("vacuum.robbie", "cleaning").await?;
    assert_eq!(robot.times(stream), opened, "it is still the same stream");
    house.stop().await
}

/// An event that comes in small pieces, one of which ends within a letter.
#[tokio::test]
async fn an_event_in_pieces() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let mut cleaning = with(&attributes(), status("cleaning"));
    cleaning.push(json!({"__class": "Ş", "type": "ığ"}));
    let event = format!("event: X\r\ndata: {}\r\n\r\n", json!(cleaning));
    for piece in event.as_bytes().chunks(50) {
        robot.says("robot/state/attributes/sse", piece).await?;
        tokio::task::yield_now().await;
    }
    house.until_it_is("vacuum.robbie", "cleaning").await?;
    house.stop().await
}

/// A list of ten thousand things is not one of a robot, and does not fill the
/// home.
#[tokio::test]
async fn there_is_an_end_to_everything_in_a_list() -> TestResult {
    let mut answers = robbie();
    let many: Vec<_> = (0..3000).map(|number| format!("p{number}")).collect();
    let presets = super::flat::capability("FanSpeedControlCapability/presets");
    answers.insert(presets, json!(many));
    let mut robot = answers["robot"].clone();
    robot["modelDetails"]["supportedAttachments"] = json!(many);
    answers.insert("robot".to_owned(), robot);
    let robot = TestRobot::start(answers).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let speeds = house.attributes("vacuum.robbie")["fan_speed_list"].clone();
    assert_eq!(speeds.as_array().map(Vec::len), Some(128));
    house.until_it_is("select.robbie_water", "low").await?;
    assert!(house.shown().len() < 180, "{}", house.shown().len());
    house.stop().await
}
