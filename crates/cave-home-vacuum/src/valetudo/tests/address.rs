// SPDX-License-Identifier: Apache-2.0
//! Who is at an address, and whether they let the home in.

use super::flat::{robbie, someone};
use super::robot::{TestRobot, Wrong};
use super::support::{House, TestResult, password, robot_at, with_robot};
use crate::label::Lang;
use crate::valetudo::{Address, RobotConfig, Status, VacuumConfig, VacuumError, Vacuums};
use std::time::Duration;

/// `robbie` and `opensesame`, as they are sent.
const RIGHT: &str = "cm9iYmllOm9wZW5zZXNhbWU=";

fn with_password(robot: &TestRobot, text: &str) -> Result<VacuumConfig, super::support::TestError> {
    Ok(VacuumConfig {
        robots: vec![RobotConfig {
            sign_in: Some(password(text)),
            ..robot_at(robot)?
        }],
        ..VacuumConfig::default()
    })
}

#[tokio::test]
async fn a_robot_with_a_password() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    robot.wants(RIGHT);
    let house = House::start(with_password(&robot, "opensesame")?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.until_status(Status::Connected).await?;
    house
        .call("vacuum.start", "vacuum.robbie", serde_json::json!({}))
        .await?;
    robot.order().await?;
    house.stop().await
}

#[tokio::test]
async fn a_wrong_password_or_none() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    robot.wants(RIGHT);
    for (config, status) in [
        (with_password(&robot, "sesame")?, Status::WrongPassword),
        (with_robot(&robot)?, Status::NeedsPassword),
    ] {
        let house = House::start(config)?;
        house.until_status(status).await?;
        assert!(status.message(Lang::En).is_some());
        assert_eq!(house.shown(), []);
        house.stop().await?;
    }
    Ok(())
}

/// The password is for a robot that asks for it.
#[tokio::test]
async fn nobody_else_gets_the_password() -> TestResult {
    // This one has none.
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_password(&robot, "opensesame")?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.stop().await?;
    assert_eq!(robot.passwords(), 0);

    let robot = TestRobot::start(robbie()).await?;
    robot.goes_wrong("robot/state/attributes/sse", Wrong::IsNoRobot);
    let house = House::start(with_password(&robot, "opensesame")?)?;
    house.until_status(Status::SomethingElse).await?;
    house.stop().await?;
    assert_eq!(robot.passwords(), 0);
    Ok(())
}

#[tokio::test]
async fn two_robots_are_two() -> TestResult {
    let one = TestRobot::start(robbie()).await?;
    let mut other = TestRobot::start(someone("PlainBlueFox", "X9")).await?;
    let config = VacuumConfig {
        robots: vec![robot_at(&one)?, robot_at(&other)?],
        ..VacuumConfig::default()
    };
    let house = House::start(config)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.until_it_is("vacuum.example_x9", "docked").await?;
    house
        .call("vacuum.start", "vacuum.example_x9", serde_json::json!({}))
        .await?;
    other.order().await?;
    one.switch_off().await;
    house.until_it_is("vacuum.robbie", "unavailable").await?;
    assert_eq!(house.state("vacuum.example_x9").as_deref(), Some("docked"));
    house.stop().await
}

/// The router has given the two addresses the other way round.
#[tokio::test]
async fn two_robots_change_places() -> TestResult {
    let one = TestRobot::start(robbie()).await?;
    let other = TestRobot::start(someone("PlainBlueFox", "X9")).await?;
    let config = VacuumConfig {
        robots: vec![robot_at(&one)?, robot_at(&other)?],
        ..VacuumConfig::default()
    };
    let house = House::start(config)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.until_it_is("vacuum.example_x9", "docked").await?;
    let (here, there) = (one.switch_off().await, other.switch_off().await);
    house.until_it_is("vacuum.robbie", "unavailable").await?;
    house
        .until_it_is("vacuum.example_x9", "unavailable")
        .await?;
    let mut one = TestRobot::start_at(there, robbie()).await?;
    let _other = TestRobot::start_at(here, someone("PlainBlueFox", "X9")).await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.until_it_is("vacuum.example_x9", "docked").await?;
    house
        .call("vacuum.start", "vacuum.robbie", serde_json::json!({}))
        .await?;
    one.order().await?;
    assert_eq!(house.home.devices().list().len(), 2);
    house.stop().await
}

/// Somebody has bought a new one, and it has got the address of the old one.
#[tokio::test]
async fn another_robot_at_the_address() -> TestResult {
    let old = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&old)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let address = old.switch_off().await;
    let _new = TestRobot::start_at(address, someone("PlainBlueFox", "X9")).await?;
    house.until_it_is("vacuum.example_x9", "docked").await?;
    assert_eq!(house.state("vacuum.robbie").as_deref(), Some("unavailable"));
    house.stop().await
}

#[tokio::test]
async fn a_robot_that_somebody_has_found() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(VacuumConfig::default())?;
    let address = Address::parse(&robot.address.to_string())?;
    house.vacuums()?.found(address.clone()).await;
    house.until_it_is("vacuum.robbie", "docked").await?;

    // It has got another address, and is found again.
    robot.switch_off().await;
    house.until_it_is("vacuum.robbie", "unavailable").await?;
    let robot = TestRobot::start(robbie()).await?;
    let moved = Address::parse(&robot.address.to_string())?;
    assert_ne!(moved, address);
    house.vacuums()?.found(moved).await;
    house.until_it_is("vacuum.robbie", "docked").await?;
    assert_eq!(house.home.devices().list().len(), 1);
    house.stop().await
}

/// An address that was a mistake is not tried for ever.
#[tokio::test]
async fn nobody_at_an_address_that_was_found() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let stream = "robot/state/attributes/sse";
    robot.goes_wrong(stream, Wrong::IsNoRobot);
    let house = House::start(VacuumConfig::default())?;
    let address = Address::parse(&robot.address.to_string())?;
    house.vacuums()?.found(address.clone()).await;
    house
        .until("ten tries", |_| robot.times(stream) == 10)
        .await?;
    // The longest pause is a fifth of a second.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(robot.times(stream), 10);
    robot.works_again(stream);
    house.vacuums()?.found(address).await;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.stop().await
}

#[tokio::test]
async fn settings_that_cannot_be_used() -> TestResult {
    let house = House::empty()?;
    for topic in ["", "a/+/b", "#", "/valetudo", "a//b"] {
        let config = VacuumConfig {
            topic: topic.to_owned(),
            ..VacuumConfig::default()
        };
        let started = Vacuums::start(config, &house.home, None);
        assert!(matches!(started, Err(VacuumError::Topic(_))), "{topic}");
    }
    let robots = (0..33).map(|number| {
        let address = Address::parse(&format!("192.0.2.{number}"))?;
        let sign_in = None;
        Ok::<_, super::support::TestError>(RobotConfig { address, sign_in })
    });
    let config = VacuumConfig {
        robots: robots.collect::<Result<_, _>>()?,
        ..VacuumConfig::default()
    };
    let started = Vacuums::start(config, &house.home, None);
    assert!(matches!(started, Err(VacuumError::TooMany)));
    house.stop().await
}

/// The robot with the password has gone, and another one is at its address.
#[tokio::test]
async fn a_password_is_not_for_whoever_comes_next() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    robot.wants(RIGHT);
    let house = House::start(with_password(&robot, "opensesame")?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let address = robot.switch_off().await;
    let next = TestRobot::start_at(address, someone("PlainBlueFox", "X9")).await?;
    house.until_it_is("vacuum.example_x9", "docked").await?;
    house.stop().await?;
    assert_eq!(next.passwords(), 0);
    Ok(())
}

/// Somebody has seen it again. Nobody waits for the end of the pause then.
#[tokio::test]
async fn a_robot_that_is_found_again_is_tried_at_once() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    robot.goes_wrong("valetudo", Wrong::Refuses(500, "starting"));
    let hour = Duration::from_secs(3600);
    let patient = crate::valetudo::link::Pace {
        first_pause: hour,
        longest_pause: hour,
        ..super::support::pace()
    };
    let house = House::start_at(with_robot(&robot)?, patient)?;
    house.until_status(Status::Unclear).await?;
    robot.works_again("valetudo");
    let address = Address::parse(&robot.address.to_string())?;
    house.vacuums()?.found(address).await;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.stop().await
}
