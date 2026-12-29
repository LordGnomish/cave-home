// SPDX-License-Identifier: Apache-2.0
//! Robots that go and come back, and homes that do.

use super::flat::{attributes, battery, capability, robbie, status, with};
use super::robot::{TestRobot, Wrong};
use super::support::{Changes, House, Log, TestResult, impatient, pace, with_robot};
use crate::valetudo::{Status, Vacuums};
use serde_json::{Value, json};

#[tokio::test]
async fn a_robot_goes_and_comes_back() -> TestResult {
    let (log, _listening) = Log::listen();
    let robot = TestRobot::start(robbie()).await?;
    let config = with_robot(&robot)?;
    let house = House::start(config)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let address = robot.switch_off().await;
    house
        .until("nothing of it is there", |house| {
            house
                .shown()
                .iter()
                .all(|(_, state)| state == "unavailable")
        })
        .await?;
    house.until_status(Status::Away).await?;
    // Nobody waits for a robot that is away.
    let services = house.home.services();
    let data = json!({"entity_id": "vacuum.robbie"});
    let _ = services
        .call("vacuum", "start", Some(data), None, false)
        .await;

    let mut answers = robbie();
    let cleaning = Value::Array(with(&attributes(), status("cleaning")));
    answers.insert("robot/state/attributes".to_owned(), cleaning);
    let mut robot = TestRobot::start_at(address, answers).await?;
    house.until_it_is("vacuum.robbie", "cleaning").await?;
    house.until_status(Status::Connected).await?;
    let lines = log.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[1].ends_with(": your robot vacuum answers again"),
        "{lines:?}"
    );
    assert_eq!(robot.orders_so_far(), []);
    robot.becomes(attributes()).await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.stop().await
}

/// The connection breaks for a moment, and the robot has moved on by then.
#[tokio::test]
async fn a_stream_that_ends_is_opened_again() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let paused = Value::Array(with(&attributes(), status("paused")));
    robot.answers("robot/state/attributes", paused);
    robot.hangs_up();
    house.until_it_is("vacuum.robbie", "paused").await?;
    house.stop().await
}

/// The robot is still there for the network and says nothing any more, not
/// even that it is there.
#[tokio::test]
async fn a_stream_that_has_gone_quiet_is_not_believed() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start_at(with_robot(&robot)?, impatient())?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    robot.goes_wrong("valetudo", Wrong::IsSilent);
    house.until_it_is("vacuum.robbie", "unavailable").await?;
    robot.works_again("valetudo");
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.stop().await
}

/// Its robots are not there until they answer, and are the same ones.
#[tokio::test]
async fn a_home_that_starts_again_knows_its_robots() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let config = with_robot(&robot)?;
    let house = House::start(config.clone())?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.until_it_is("switch.robbie_quiet_time", "on").await?;
    let named = house
        .home
        .entities()
        .rename("vacuum.robbie", Some("Staubi"))?;
    assert_eq!(named.entity_id, "vacuum.robbie");
    let before: Vec<String> = house.shown().into_iter().map(|(id, _)| id).collect();

    // It has lost its carpet mode with a new version of its software.
    let mut capabilities = robbie()["robot/capabilities"].clone();
    if let Some(list) = capabilities.as_array_mut() {
        list.retain(|name| name != "CarpetModeControlCapability");
    }
    let mut house = house.restart().await?;
    assert_eq!(house.state("vacuum.robbie").as_deref(), Some("unavailable"));
    robot.answers("robot/capabilities", capabilities);
    let presets = capability("WaterUsageControlCapability/presets");
    robot.goes_wrong(&presets, Wrong::Refuses(500, "later"));
    house.start_robots(config.clone(), pace())?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let state = house.home.states().get("vacuum.robbie").ok_or("no robot")?;
    assert_eq!(state.name(), "Staubi");
    // As long as it has not said everything, nothing is removed.
    let now: Vec<String> = house.shown().into_iter().map(|(id, _)| id).collect();
    assert_eq!(now, before);
    assert_eq!(
        house.state("select.robbie_water").as_deref(),
        Some("unavailable")
    );

    robot.works_again(&presets);
    robot.hangs_up();
    let carpet = "switch.robbie_more_suction_on_carpets";
    house
        .until("what it cannot do any more is gone", |house| {
            house.state(carpet).is_none()
        })
        .await?;
    house.until_it_is("select.robbie_water", "low").await?;
    let now: Vec<String> = house.shown().into_iter().map(|(id, _)| id).collect();
    let expected: Vec<String> = before.into_iter().filter(|id| id != carpet).collect();
    assert_eq!(now, expected);
    house.stop().await
}

/// A robot that has just started does not know its dock yet. What a person has
/// called it is not lost for that.
#[tokio::test]
async fn a_dock_that_is_not_known_yet_is_not_gone() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let config = with_robot(&robot)?;
    let house = House::start(config.clone())?;
    house.until_it_is("sensor.robbie_dock", "idle").await?;
    let mut house = house.restart().await?;
    let without: Vec<Value> = attributes()
        .into_iter()
        .filter(|one| one["__class"] != "DockStatusStateAttribute")
        .collect();
    robot.answers("robot/state/attributes", Value::Array(without));
    house.start_robots(config, pace())?;
    house.until_it_is("select.robbie_water", "low").await?;
    house.until_it_is("switch.robbie_quiet_time", "on").await?;
    assert_eq!(
        house.state("sensor.robbie_dock").as_deref(),
        Some("unavailable")
    );
    robot.becomes(attributes()).await?;
    house.until_it_is("sensor.robbie_dock", "idle").await?;
    house.stop().await
}

/// Somebody has taken a thing of the robot out of the home.
#[tokio::test]
async fn what_a_person_removes_stays_away() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("sensor.robbie_battery", "100").await?;
    house.home.remove_entity("sensor.robbie_battery")?;
    let low = with(&attributes(), battery(55, "discharging"));
    let low = with(&low, status("cleaning"));
    robot.becomes(low).await?;
    house.until_it_is("vacuum.robbie", "cleaning").await?;
    robot.becomes(attributes()).await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    assert_eq!(house.state("sensor.robbie_battery"), None);
    house.stop().await
}

#[tokio::test]
async fn an_end_leaves_nothing_that_can_be_asked() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let mut house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let has_service = |house: &House| {
        let services = house.home.services().services();
        services.contains_key("valetudo") || services["vacuum"].contains_key("clean_area")
    };
    assert!(has_service(&house));
    let mut changes = Changes::of(&house.home);
    house.stop_vacuums().await?;
    assert!(!has_service(&house));
    assert_eq!(changes.so_far("vacuum.robbie"), ["unavailable"]);
    let is_away = |(_, state): &(String, String)| state == "unavailable";
    assert!(house.shown().iter().all(is_away));
    house.stop().await
}

/// Nobody has said that it is to stop, and nothing listens to the robot any
/// more. It is not sent off by a home that would not see it come back.
#[tokio::test]
async fn robots_that_are_only_let_go() -> TestResult {
    let mut robot = TestRobot::start(robbie()).await?;
    let mut house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.drop_robots();
    house
        .refusal("vacuum.start", "vacuum.robbie", json!({}))
        .await?;
    assert_eq!(robot.orders_so_far(), []);
    house.stop().await
}

/// The home stops first. The robots end all the same, and by themselves.
#[tokio::test]
async fn a_home_that_has_stopped() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let mut house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.home.stop().await?;
    robot
        .becomes(with(&attributes(), status("cleaning")))
        .await?;
    house.stop_vacuums().await?;
    let config = with_robot(&robot)?;
    assert!(Vacuums::start(config, &house.home, None).is_err());
    Ok(())
}
