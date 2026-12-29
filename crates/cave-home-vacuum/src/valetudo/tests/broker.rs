// SPDX-License-Identifier: Apache-2.0
//! Robots that talk to the household's broker, and robots that are seen both
//! ways.

use super::ear::Ear;
use super::flat::{ROBBIE, map, robbie, robbie_on_a_broker};
use super::robot::TestRobot;
use super::support::{House, TestError, TestResult, pace, robot_at, with_robot, within};
use crate::valetudo::VacuumConfig;
use crate::valetudo::link::Pace;
use cave_home_hub::{DeviceInfo, Home, NewEntity};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, LocalClient, Server};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use serde_json::{Value, json};
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

fn server() -> Server {
    Server::new(Broker::new(
        BrokerConfig::default(),
        Authenticator::default(),
    ))
}

/// A robot at a broker: it says things, and hears what it is asked for.
struct Speaker {
    client: LocalClient,
    topic: String,
}

impl Speaker {
    async fn start(server: &Server, topic: &str) -> Result<Self, TestError> {
        let client = server.local_client(topic).await?;
        for filter in ["+/+/set", "+/+/reset/set"] {
            client.subscribe(&format!("{topic}/{filter}")).await?;
        }
        Ok(Self {
            client,
            topic: topic.to_owned(),
        })
    }

    async fn says(&self, below: &str, payload: impl Into<Vec<u8>> + Send) -> TestResult {
        let topic = format!("{}/{below}", self.topic);
        let publisher = self.client.publisher();
        publisher
            .publish_retained(&topic, payload.into(), QoS::AtLeastOnce)
            .await?;
        Ok(())
    }

    async fn says_everything(&self) -> TestResult {
        for (below, payload) in robbie_on_a_broker() {
            self.says(&below, payload).await?;
        }
        Ok(())
    }

    /// The next thing it is asked for: the topic below its own, and the payload.
    async fn order(&mut self) -> Result<(String, String), TestError> {
        let message = within("an order", self.client.next()).await?;
        let message = message.ok_or("the broker has ended")?;
        assert!(!message.retained);
        let below = message.topic.strip_prefix(&*self.topic);
        let below = below.unwrap_or_default().trim_start_matches('/');
        let payload = String::from_utf8(message.payload.to_vec())?;
        Ok((below.to_owned(), payload))
    }
}

fn robbies_topic() -> String {
    format!("valetudo/{ROBBIE}")
}

/// Nobody has written anything down.
#[tokio::test]
async fn a_robot_at_the_broker_appears_by_itself() -> TestResult {
    let server = server();
    let mut robot = Speaker::start(&server, &robbies_topic()).await?;
    robot.says_everything().await?;
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house
        .until_it_is("sensor.robbie_main_brush", "9000")
        .await?;
    let expected = [
        ("binary_sensor.robbie_change_dust_bag", "off"),
        ("binary_sensor.robbie_charging", "off"),
        ("binary_sensor.robbie_dust_bin_full", "off"),
        ("binary_sensor.robbie_mop_in_place", "on"),
        ("binary_sensor.robbie_on_its_dock", "on"),
        ("binary_sensor.robbie_water_tank_in_place", "off"),
        ("button.robbie_clean_bath", "unknown"),
        ("button.robbie_clean_cocuk_odasi", "unknown"),
        ("button.robbie_clean_hall", "unknown"),
        ("button.robbie_clean_kitchen", "unknown"),
        ("button.robbie_empty_the_dust_bin", "unknown"),
        ("button.robbie_filter_is_new", "unknown"),
        ("button.robbie_main_brush_is_new", "unknown"),
        ("select.robbie_suction", "medium"),
        ("sensor.robbie_battery", "100"),
        ("sensor.robbie_cleaned_area", "18.4"),
        ("sensor.robbie_cleaning_time", "25"),
        ("sensor.robbie_dock", "idle"),
        ("sensor.robbie_filter", "93"),
        ("sensor.robbie_main_brush", "9000"),
        ("sensor.robbie_problem", "No problem"),
        ("switch.robbie_more_suction_on_carpets", "off"),
        ("vacuum.robbie", "docked"),
    ];
    super::home::expect(&house, &expected);
    assert_eq!(
        house.attributes("vacuum.robbie")["rooms"]["17"],
        "Çocuk odası"
    );

    let error = json!({"severity": {}, "subsystem": "motors", "message": "Wheel jammed"});
    robot
        .says("StatusStateAttribute/error", error.to_string())
        .await?;
    robot.says("StatusStateAttribute/status", "error").await?;
    house.until_it_is("vacuum.robbie", "error").await?;
    let sentence = "A wheel is stuck. Lift it and clear the wheel.";
    house.until_it_is("sensor.robbie_problem", sentence).await?;
    let events = json!({"b": {"__class": "DustBinFullValetudoEvent", "processed": false}});
    robot
        .says("ValetudoEvents/valetudo_events", events.to_string())
        .await?;
    house
        .until_it_is("binary_sensor.robbie_dust_bin_full", "on")
        .await?;

    for (service, entity_id, data, below, payload) in [
        (
            "vacuum.start",
            "vacuum.robbie",
            json!({}),
            "BasicControlCapability/operation/set",
            "START",
        ),
        (
            "vacuum.set_fan_speed",
            "vacuum.robbie",
            json!({"fan_speed": "max"}),
            "FanSpeedControlCapability/preset/set",
            "max",
        ),
        (
            "switch.turn_on",
            "switch.robbie_more_suction_on_carpets",
            json!({}),
            "CarpetModeControlCapability/enabled/set",
            "ON",
        ),
        (
            "button.press",
            "button.robbie_main_brush_is_new",
            json!({}),
            "ConsumableMonitoringCapability/brush-main/reset/set",
            "PERFORM",
        ),
    ] {
        house.call(service, entity_id, data).await?;
        assert_eq!(robot.order().await?, (below.to_owned(), payload.to_owned()));
    }
    let rooms = json!({"rooms": ["Kitchen"], "repeats": 2});
    house
        .call("valetudo.clean_rooms", "vacuum.robbie", rooms)
        .await?;
    let (below, payload) = robot.order().await?;
    assert_eq!(below, "MapSegmentationCapability/clean/set");
    let payload: Value = serde_json::from_str(&payload)?;
    assert_eq!(payload, json!({"segment_ids": ["16"], "iterations": 2}));
    house.stop().await?;
    server.stop().await;
    Ok(())
}

#[tokio::test]
async fn a_robot_leaves_the_broker_and_comes_back() -> TestResult {
    let server = server();
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    let robot = Speaker::start(&server, &robbies_topic()).await?;
    robot.says_everything().await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    // It describes itself anew, because it has found out more about itself.
    robot.says("$state", "init").await?;
    robot.says("BatteryStateAttribute/level", "42").await?;
    house.until_it_is("sensor.robbie_battery", "42").await?;
    assert_eq!(house.state("vacuum.robbie").as_deref(), Some("docked"));
    robot.says("$state", "alert").await?;
    robot.says("BatteryStateAttribute/level", "43").await?;
    house.until_it_is("sensor.robbie_battery", "43").await?;
    assert_eq!(house.state("vacuum.robbie").as_deref(), Some("docked"));
    for word in ["lost", "disconnected"] {
        robot.says("$state", word).await?;
        house.until_it_is("vacuum.robbie", "unavailable").await?;
        robot.says("$state", "init").await?;
        robot.says("$state", "ready").await?;
        house.until_it_is("vacuum.robbie", "docked").await?;
    }
    // Nobody hears what is said to a robot that has gone without a word.
    drop(robot);
    let error = house
        .refusal("vacuum.start", "vacuum.robbie", json!({}))
        .await?;
    assert!(error.contains("not connected to your home"), "{error}");
    server.stop().await;
    house.until_it_is("vacuum.robbie", "unavailable").await?;
    house.stop().await
}

/// Below the same topic there can be anything.
#[tokio::test]
async fn what_is_no_robot_is_none() -> TestResult {
    let server = server();
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    let other = Speaker::start(&server, "valetudo/NoRobot").await?;
    other.says("$implementation", "Somethingelse").await?;
    other.says("$nodes", "BasicControlCapability").await?;
    other.says("$state", "ready").await?;
    other.says("$name", vec![0xff, 0xfe]).await?;
    let odd = Speaker::start(&server, "valetudo/odd").await?;
    odd.says("$implementation", "Valetudo").await?;
    odd.says("$name", "x".repeat(100_000)).await?;
    odd.says(
        "$nodes",
        "BatteryStateAttribute, ,a b,StatusStateAttribute,MapData",
    )
    .await?;
    odd.says("BatteryStateAttribute/level", "NaN").await?;
    odd.says("StatusStateAttribute/status", "not a word")
        .await?;
    odd.says("StatusStateAttribute/error", "{\"message\": 7")
        .await?;
    odd.says("MapData/segments", "[1, 2]").await?;
    odd.says("MapData/map-data", "no map").await?;
    odd.says("$state", "ready").await?;
    house.until_it_is("vacuum.robot_vacuum", "unknown").await?;
    house
        .until_it_is("sensor.robot_vacuum_battery", "unknown")
        .await?;
    assert_eq!(house.home.devices().list().len(), 1);
    house.stop().await
}

/// There is room for so many robots, and what is none takes none of it.
#[tokio::test]
async fn others_do_not_take_the_place_of_a_robot() -> TestResult {
    let server = server();
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    let first = Speaker::start(&server, "valetudo/first").await?;
    first.says_everything().await?;
    first.says("$name", "First").await?;
    house.until_it_is("vacuum.first", "docked").await?;
    let others = server.local_client("others").await?;
    let publisher = others.publisher();
    for number in 0..100 {
        let topic = format!("valetudo/other{number}/$implementation");
        publisher
            .publish_retained(&topic, "Other", QoS::AtMostOnce)
            .await?;
    }
    // Everything before this has been heard.
    first.says("BatteryStateAttribute/level", "43").await?;
    house.until_it_is("sensor.first_battery", "43").await?;
    let robot = Speaker::start(&server, &robbies_topic()).await?;
    robot.says_everything().await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.stop().await
}

/// `valetudo` is only how it is called without a setting.
#[tokio::test]
async fn a_household_with_topics_of_its_own() -> TestResult {
    let server = server();
    let robot = Speaker::start(&server, "home/floor/vac").await?;
    robot.says_everything().await?;
    robot.says("$name", "Valetudo X1 vac").await?;
    let mut house = House::empty()?;
    let config = VacuumConfig {
        topic: "home/floor".to_owned(),
        ..VacuumConfig::default()
    };
    house.listen(config, &server, pace()).await?;
    // The name that Valetudo makes is none for a household; the model is.
    house.until_it_is("vacuum.x1", "docked").await?;
    house.stop().await
}

/// The map comes as a zlib stream, and one that never ends is no map.
#[tokio::test]
async fn the_map_on_the_broker() -> TestResult {
    let pack = |text: &[u8]| -> std::io::Result<Vec<u8>> {
        let mut packed = ZlibEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(text)?;
        packed.finish()
    };
    let server = server();
    let robot = Speaker::start(&server, &robbies_topic()).await?;
    robot.says_everything().await?;
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let picture = |house: &House| house.vacuums().ok()?.picture("vacuum.robbie");
    let mut long = b"{\"pixelSize\": 5}".to_vec();
    long.resize(64 * 1024 * 1024, b' ');
    robot.says("MapData/map-data", pack(&long)?).await?;
    robot.says("BatteryStateAttribute/level", "41").await?;
    house.until_it_is("sensor.robbie_battery", "41").await?;
    assert_eq!(picture(&house), None);
    robot
        .says("MapData/map-data", pack(map().to_string().as_bytes())?)
        .await?;
    house
        .until("there is a picture", |house| picture(house).is_some())
        .await?;
    house.stop().await
}

/// What Robbie answers when he is on a broker with the name `name` as well.
fn robbie_with_broker(name: &str) -> super::flat::Answers {
    let mut answers = robbie();
    let interface = json!({
        "enabled": true, "identity": {"identifier": name}, "customizations": {"topicPrefix": ""},
        "connection": {"host": "192.0.2.1"},
    });
    answers.insert("valetudo/config/interfaces/mqtt".to_owned(), interface);
    answers
}

/// How many entities and devices there are.
fn count(house: &House) -> (usize, usize) {
    (house.shown().len(), house.home.devices().list().len())
}

/// Whichever way it is seen first, and whatever it is called on the broker.
#[tokio::test]
async fn a_robot_that_is_seen_both_ways_is_one() -> TestResult {
    for (name, is_broker_first) in [
        ("", true),
        ("", false),
        ("upstairs", true),
        ("upstairs", false),
    ] {
        let server = server();
        let topic = match name {
            "" => robbies_topic(),
            name => format!("valetudo/{name}"),
        };
        let mut speaker = Speaker::start(&server, &topic).await?;
        let mut robot = TestRobot::start(robbie_with_broker(name)).await?;
        let mut house = House::empty()?;
        if is_broker_first {
            speaker.says_everything().await?;
            house
                .listen(VacuumConfig::default(), &server, pace())
                .await?;
            house.until_it_is("vacuum.robbie", "docked").await?;
            house.stop_vacuums().await?;
        }
        house.listen(with_robot(&robot)?, &server, pace()).await?;
        let everything = |house: &House| {
            count(house) == (33, 1)
                && house
                    .state("switch.robbie_quiet_time")
                    .is_some_and(|state| state == "on")
        };
        house.until("everything is there", everything).await?;
        if !is_broker_first {
            speaker.says_everything().await?;
        }
        // Its address knows more, and is asked.
        house
            .call("vacuum.start", "vacuum.robbie", json!({}))
            .await?;
        robot.order().await?;

        // Its page is gone, and the broker still has it.
        robot.switch_off().await;
        house
            .until_it_is("switch.robbie_quiet_time", "unavailable")
            .await?;
        house.until_it_is("vacuum.robbie", "docked").await?;
        house
            .call("vacuum.pause", "vacuum.robbie", json!({}))
            .await?;
        assert_eq!(speaker.order().await?.1, "PAUSE");
        assert_eq!(count(&house), (33, 1), "{name} {is_broker_first}");
        speaker.says("$state", "lost").await?;
        house.until_it_is("vacuum.robbie", "unavailable").await?;
        house.stop().await?;
    }
    Ok(())
}

/// It says on the broker which address it has, and is found there, with
/// everything that it does not say on the broker.
#[tokio::test]
async fn a_robot_on_the_broker_is_found_at_its_address() -> TestResult {
    let server = server();
    let speaker = Speaker::start(&server, &robbies_topic()).await?;
    speaker.says_everything().await?;
    speaker
        .says("WifiConfigurationCapability/ips", "198.51.100.7,127.0.0.1")
        .await?;
    let robot = TestRobot::start(robbie_with_broker("")).await?;
    let port = robot.address.port();
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, Pace { port, ..pace() })
        .await?;
    house.until_it_is("switch.robbie_quiet_time", "on").await?;
    assert_eq!(house.home.devices().list().len(), 1);
    house.stop().await?;
    assert!(robot.times("valetudo") > 0);

    // At this address is somebody else.
    robot.answers("valetudo", json!({"systemId": "PlainBlueFox"}));
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, Pace { port, ..pace() })
        .await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let tries = robot.times("valetudo");
    house
        .until("it is tried", |_| robot.times("valetudo") > tries + 1)
        .await?;
    assert_eq!(house.home.devices().list().len(), 1);
    assert_eq!(house.state("switch.robbie_quiet_time"), None);
    house.stop().await
}

/// The new robot has the same name on the broker as the old one.
#[tokio::test]
async fn a_name_on_the_broker_goes_to_another_robot() -> TestResult {
    let server = server();
    let speaker = Speaker::start(&server, "valetudo/vac").await?;
    let old = TestRobot::start(robbie_with_broker("vac")).await?;
    let mut answers = robbie_with_broker("vac");
    answers.insert("valetudo".to_owned(), json!({"systemId": "PlainBlueFox"}));
    let customizations = "valetudo/config/customizations".to_owned();
    answers.insert(customizations, json!({"friendlyName": "Neo"}));
    let new = TestRobot::start(answers).await?;
    let config = VacuumConfig {
        robots: vec![robot_at(&old)?],
        ..VacuumConfig::default()
    };
    let mut house = House::empty()?;
    house.listen(config, &server, pace()).await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    speaker.says_everything().await?;
    house.vacuums()?.found(robot_at(&new)?.address).await;
    house.until_it_is("vacuum.neo", "docked").await?;
    // Both are there, and each at its own address.
    assert_eq!(house.state("vacuum.robbie").as_deref(), Some("docked"));
    old.switch_off().await;
    house.until_it_is("vacuum.robbie", "unavailable").await?;
    new.switch_off().await;
    // What the broker says now is about the new one.
    house
        .until_it_is("switch.neo_quiet_time", "unavailable")
        .await?;
    house
        .until("the new one is there", |house| {
            let shown = house.shown();
            shown
                .iter()
                .any(|(id, state)| id.starts_with("vacuum.neo") && state == "docked")
        })
        .await?;
    assert_eq!(house.state("vacuum.robbie").as_deref(), Some("unavailable"));
    house.stop().await
}

/// It does not say at its address by which name it is on the broker. Without a
/// setting that is its id.
#[tokio::test]
async fn a_robot_whose_name_on_the_broker_is_its_id() -> TestResult {
    for is_broker_first in [true, false] {
        let server = server();
        let speaker = Speaker::start(&server, &robbies_topic()).await?;
        let robot = TestRobot::start(robbie()).await?;
        let mut house = House::empty()?;
        if is_broker_first {
            speaker.says_everything().await?;
            house
                .listen(VacuumConfig::default(), &server, pace())
                .await?;
            house.until_it_is("vacuum.robbie", "docked").await?;
            house.vacuums()?.found(robot_at(&robot)?.address).await;
        } else {
            house.listen(with_robot(&robot)?, &server, pace()).await?;
        }
        house.until_it_is("switch.robbie_quiet_time", "on").await?;
        speaker.says_everything().await?;
        robot.switch_off().await;
        house
            .until_it_is("switch.robbie_quiet_time", "unavailable")
            .await?;
        house.until_it_is("vacuum.robbie", "docked").await?;
        assert_eq!(count(&house), (33, 1), "{is_broker_first}");
        house.stop().await?;
    }
    Ok(())
}

/// Somebody has it talk to the broker, by a name of its own, while the home is
/// connected to it. For a moment they are two, until it says at its address
/// that it is the one.
#[tokio::test]
async fn two_that_turn_out_to_be_one() -> TestResult {
    let server = server();
    let mut speaker = Speaker::start(&server, "valetudo/upstairs").await?;
    let robot = TestRobot::start(robbie()).await?;
    let mut house = House::empty()?;
    house.listen(with_robot(&robot)?, &server, pace()).await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    speaker.says_everything().await?;
    house
        .until("there are two", |house| count(house).1 == 2)
        .await?;
    let interface = "valetudo/config/interfaces/mqtt";
    robot.answers(interface, robbie_with_broker("upstairs")[interface].clone());
    robot.hangs_up();
    house
        .until("there is one", |house| count(house) == (33, 1))
        .await?;
    robot.switch_off().await;
    house
        .until_it_is("switch.robbie_quiet_time", "unavailable")
        .await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house
        .call("vacuum.start", "vacuum.robbie", json!({}))
        .await?;
    assert_eq!(speaker.order().await?.1, "START");
    house.stop().await
}

/// It had a name of its own on the broker, and now has the usual one again.
#[tokio::test]
async fn a_robot_gives_up_its_name_on_the_broker() -> TestResult {
    let server = server();
    let named = Speaker::start(&server, "valetudo/upstairs").await?;
    named.says_everything().await?;
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let robot = TestRobot::start(robbie_with_broker("upstairs")).await?;
    house.vacuums()?.found(robot_at(&robot)?.address).await;
    house.until_it_is("switch.robbie_quiet_time", "on").await?;
    named.says("$state", "disconnected").await?;
    let speaker = Speaker::start(&server, &robbies_topic()).await?;
    speaker.says_everything().await?;
    speaker.says("BatteryStateAttribute/level", "44").await?;
    robot.switch_off().await;
    house.until_it_is("sensor.robbie_battery", "44").await?;
    assert_eq!(count(&house), (33, 1));
    house.stop().await
}

/// Two robots with an address, one after the other with the same name on the
/// broker. `upstairs` is now that of the second one.
async fn two_with_one_name(server: &Server) -> Result<(House, TestRobot, TestRobot), TestError> {
    let named = |id: &str, name: &str| {
        let mut answers = robbie_with_broker("upstairs");
        answers.insert("valetudo".to_owned(), json!({"systemId": id}));
        let customizations = "valetudo/config/customizations".to_owned();
        answers.insert(customizations, json!({"friendlyName": name}));
        answers
    };
    let alfa = TestRobot::start(named(ROBBIE, "Alfa")).await?;
    let mut house = House::empty()?;
    house.listen(with_robot(&alfa)?, server, pace()).await?;
    house.until_it_is("vacuum.alfa", "docked").await?;
    let zeta = TestRobot::start(named("PlainBlueFox", "Zeta")).await?;
    house.vacuums()?.found(robot_at(&zeta)?.address).await;
    house.until_it_is("vacuum.zeta", "docked").await?;
    Ok((house, alfa, zeta))
}

/// An order goes to the robot it is for, also after the home has started again.
#[tokio::test]
async fn two_robots_that_had_one_name_stay_two() -> TestResult {
    let server = server();
    let (house, mut alfa, mut zeta) = two_with_one_name(&server).await?;
    assert_eq!(house.home.devices().list().len(), 2);
    let mut house = house.restart().await?;
    for _ in 0..2 {
        let config = VacuumConfig {
            robots: vec![robot_at(&zeta)?, robot_at(&alfa)?],
            ..VacuumConfig::default()
        };
        house.listen(config, &server, pace()).await?;
        for (id, robot) in [("vacuum.alfa", &mut alfa), ("vacuum.zeta", &mut zeta)] {
            house.until_it_is(id, "docked").await?;
            house.call("vacuum.start", id, json!({})).await?;
            robot.order().await?;
        }
        assert_eq!(
            (alfa.orders_so_far(), zeta.orders_so_far()),
            (vec![], vec![])
        );
        assert_eq!(house.home.devices().list().len(), 2);
        house = house.restart().await?;
    }
    house.stop().await
}

/// The home cannot tell which of the two is on the broker as long as neither
/// answers at its address, and does not guess.
#[tokio::test]
async fn a_name_that_two_robots_had_is_nobodys_until_one_says_so() -> TestResult {
    let server = server();
    let (house, _alfa, zeta) = two_with_one_name(&server).await?;
    let mut house = house.restart().await?;
    let speaker = Speaker::start(&server, "valetudo/upstairs").await?;
    speaker.says_everything().await?;
    let other = Speaker::start(&server, "valetudo/other").await?;
    other.says_everything().await?;
    other.says("$name", "Other").await?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    house.until_it_is("vacuum.other", "docked").await?;
    for id in ["vacuum.alfa", "vacuum.zeta"] {
        assert_eq!(house.state(id).as_deref(), Some("unavailable"));
    }
    assert_eq!(house.home.devices().list().len(), 3);
    house.vacuums()?.found(robot_at(&zeta)?.address).await;
    house.until_it_is("vacuum.zeta", "docked").await?;
    speaker.says("BatteryStateAttribute/level", "44").await?;
    zeta.switch_off().await;
    house.until_it_is("sensor.zeta_battery", "44").await?;
    assert_eq!(house.state("vacuum.alfa").as_deref(), Some("unavailable"));
    house.stop().await
}

/// Valetudo stays signed in at the broker while it is away, and gets later what
/// the broker has kept for it. An order is for now.
#[tokio::test]
async fn an_order_does_not_wait_for_a_robot_that_is_away() -> TestResult {
    let server = server();
    let mut robot = Speaker::start(&server, &robbies_topic()).await?;
    robot.says_everything().await?;
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house
        .call("vacuum.start", "vacuum.robbie", json!({}))
        .await?;
    let message = within("an order", robot.client.next()).await?;
    let message = message.ok_or("the broker has ended")?;
    assert_eq!(message.qos, QoS::AtMostOnce);
    house.stop().await
}

/// It counts for ten seconds while it is on its way. When the robot is away nobody
/// hears it, now or later, and whoever has asked is told that.
#[tokio::test]
async fn an_order_is_for_now() -> TestResult {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    let server = Arc::new(Server::new(Broker::new(BrokerConfig::default(), auth)));
    let speaker = Speaker {
        client: server.local_client("speaker").await?,
        topic: robbies_topic(),
    };
    speaker.says_everything().await?;
    let mut robot = Ear::at(&server, &format!("{}/+/+/set", robbies_topic())).await?;
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    let id = "vacuum.robbie";
    house.until_it_is(id, "docked").await?;
    house.call("vacuum.start", id, json!({})).await?;
    let told = ("START".to_owned(), QoS::AtMostOnce, Some(10));
    assert_eq!(robot.hears().await?, told);

    robot.loses_connection().await?;
    let asked = house.call("vacuum.start", id, json!({})).await;
    let said = asked.err().ok_or("it was done")?.to_string();
    assert!(said.contains("is not connected to your home"), "{said}");
    let mut robot = Ear::is_back(&server).await?;
    house.call("vacuum.stop", id, json!({})).await?;
    assert_eq!(robot.hears().await?.0, "STOP", "this one is new");
    house.stop().await
}

/// Without a setting the name ends with the id of the robot, whatever it is
/// called on the broker (`ValetudoHelper.js`).
#[tokio::test]
async fn a_name_that_nobody_has_chosen() -> TestResult {
    for (said, id) in [
        ("Valetudo X1 QuietRedOtter", "vacuum.x1"),
        ("Valetudo X1 vac", "vacuum.x1"),
        // A person has written these.
        ("Valetudo Upstairs", "vacuum.valetudo_upstairs"),
        ("Valetudo Upper Floor", "vacuum.valetudo_upper_floor"),
        ("Robbie QuietRedOtter", "vacuum.robbie_quietredotter"),
    ] {
        let server = server();
        let robot = Speaker::start(&server, "valetudo/vac").await?;
        robot.says_everything().await?;
        robot.says("$name", said).await?;
        let mut house = House::empty()?;
        house
            .listen(VacuumConfig::default(), &server, pace())
            .await?;
        house.until_it_is(id, "docked").await?;
        house.stop().await?;
    }
    Ok(())
}

/// It is connected at its address when somebody has it talk to the broker by a
/// name of its own. It says there where it is, and is asked whether it is the
/// same.
#[tokio::test]
async fn a_connected_robot_that_appears_on_the_broker_too() -> TestResult {
    let server = server();
    let robot = TestRobot::start(robbie()).await?;
    let port = robot.address.port();
    let mut house = House::empty()?;
    let pace = Pace { port, ..pace() };
    house.listen(with_robot(&robot)?, &server, pace).await?;
    house.until_it_is("switch.robbie_quiet_time", "on").await?;
    let stream = "robot/state/attributes/sse";
    let opened = robot.times(stream);
    let interface = "valetudo/config/interfaces/mqtt";
    robot.answers(interface, robbie_with_broker("upstairs")[interface].clone());
    let speaker = Speaker::start(&server, "valetudo/upstairs").await?;
    speaker
        .says("WifiConfigurationCapability/ips", "127.0.0.1")
        .await?;
    speaker.says_everything().await?;
    let asked = robot.times(interface);
    house
        .until("it is asked again", |_| robot.times(interface) > asked)
        .await?;
    house
        .until("it is one", |house| {
            let name = ("mqtt".to_owned(), "upstairs".to_owned());
            let devices = house.home.devices().list();
            count(house) == (33, 1) && devices[0].identifiers.contains(&name)
        })
        .await?;
    assert_eq!(robot.times(stream), opened);
    robot.switch_off().await;
    house
        .until_it_is("switch.robbie_quiet_time", "unavailable")
        .await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    assert_eq!(count(&house), (33, 1));
    house.stop().await
}

/// A robot that talks a lot has room for so much, and the next one its own.
#[tokio::test]
async fn what_a_robot_says_has_a_limit_together() -> TestResult {
    let server = server();
    let talker = Speaker::start(&server, "valetudo/talker").await?;
    talker.says_everything().await?;
    talker.says("$name", "Talker").await?;
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    house.until_it_is("vacuum.talker", "docked").await?;
    for number in 0..20 {
        let below = format!("StatusStateAttribute/more{number}");
        talker.says(&below, "x".repeat(60_000)).await?;
    }
    // There is no room for something this long, and what is short still changes.
    let full = json!({"b": {"__class": "DustBinFullValetudoEvent", "processed": false}});
    let long = format!("{full}{}", " ".repeat(60_000));
    talker.says("ValetudoEvents/valetudo_events", long).await?;
    talker
        .says("CurrentStatisticsCapability/time", "60")
        .await?;
    talker
        .says("StatusStateAttribute/status", "cleaning")
        .await?;
    house.until_it_is("vacuum.talker", "cleaning").await?;
    house
        .until_it_is("sensor.talker_cleaning_time", "1")
        .await?;
    let bin = house.state("binary_sensor.talker_dust_bin_full");
    assert_eq!(bin.as_deref(), Some("off"));
    let robot = Speaker::start(&server, &robbies_topic()).await?;
    robot.says_everything().await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    house.stop().await
}

/// In a home from before, two robots that had one name are one device. One of
/// them was on the broker first and is called after its name there.
#[tokio::test]
async fn two_robots_that_are_one_device_already() -> TestResult {
    let server = server();
    let house = House::empty()?;
    let identifiers = [
        ("mqtt", "upstairs"),
        ("valetudo", "PlainBlueFox"),
        ("valetudo", ROBBIE),
    ];
    let identifiers = identifiers.map(|(kind, id)| (kind.to_owned(), id.to_owned()));
    for (id, name) in [("upstairs", "Alfa"), ("PlainBlueFox", "Zeta")] {
        let robot = NewEntity {
            platform: "valetudo".to_owned(),
            unique_id: id.to_owned(),
            domain: "vacuum".to_owned(),
            name: name.to_owned(),
            device: Some(DeviceInfo {
                identifiers: identifiers.to_vec(),
                ..DeviceInfo::default()
            }),
        };
        house.home.add(robot, None)?;
    }
    let mut house = house.restart().await?;
    let mut alfa = TestRobot::start(robbie()).await?;
    let mut answers = robbie();
    answers.insert("valetudo".to_owned(), json!({"systemId": "PlainBlueFox"}));
    let mut zeta = TestRobot::start(answers).await?;
    let config = VacuumConfig {
        robots: vec![robot_at(&alfa)?, robot_at(&zeta)?],
        ..VacuumConfig::default()
    };
    house.listen(config, &server, pace()).await?;
    for (id, robot) in [("vacuum.alfa", &mut alfa), ("vacuum.zeta", &mut zeta)] {
        house.until_it_is(id, "docked").await?;
        house.call("vacuum.start", id, json!({})).await?;
        robot.order().await?;
    }
    assert_eq!(
        (alfa.orders_so_far(), zeta.orders_so_far()),
        (vec![], vec![])
    );
    house.stop().await
}

/// A robot with this id and this name, that is `topic` on the broker.
fn named(id: &str, name: &str, topic: &str) -> super::flat::Answers {
    let mut answers = robbie_with_broker(topic);
    answers.insert("valetudo".to_owned(), json!({"systemId": id}));
    let customizations = "valetudo/config/customizations".to_owned();
    answers.insert(customizations, json!({"friendlyName": name}));
    answers
}

const MQTT: &str = "valetudo/config/interfaces/mqtt";

/// The robot `name` on the broker, at this address.
async fn speaker(
    server: &Server,
    topic: &str,
    name: &str,
    address: &str,
) -> Result<Speaker, TestError> {
    let speaker = Speaker::start(server, &format!("valetudo/{topic}")).await?;
    speaker.introduces_itself(name, address).await?;
    Ok(speaker)
}

impl Speaker {
    async fn introduces_itself(&self, name: &str, address: &str) -> TestResult {
        for (below, payload) in robbie_on_a_broker() {
            // Last, so that everything is there at once.
            if below != "$state" && below != "$name" {
                self.says(&below, payload).await?;
            }
        }
        self.says("$name", name).await?;
        self.says("WifiConfigurationCapability/ips", address)
            .await?;
        self.says("$state", "ready").await
    }
}

/// The entity ids of everything that is called after `name`.
fn things_of(house: &House, name: &str) -> Vec<String> {
    let ids = house.shown().into_iter().map(|(id, _)| id);
    let is_its = |id: &String| {
        let id = id.split_once('.').map_or("", |(_, id)| id);
        id == name || id.starts_with(&format!("{name}_"))
    };
    ids.filter(is_its).collect()
}

/// A home that knows Alfa, who was `up` on the broker and is switched off now.
async fn without_alfa(server: &Server) -> Result<House, TestError> {
    let alfa = TestRobot::start(named(ROBBIE, "Alfa", "up")).await?;
    let mut house = House::empty()?;
    house.listen(with_robot(&alfa)?, server, pace()).await?;
    house.until_it_is("switch.alfa_quiet_time", "on").await?;
    assert_eq!(things_of(&house, "alfa").len(), 33);
    house.restart().await
}

/// A new robot has the name of the old one, which is switched off.
#[tokio::test]
async fn a_new_robot_with_the_name_of_one_that_is_away() -> TestResult {
    let server = server();
    let mut house = without_alfa(&server).await?;
    let mut zeta = TestRobot::start(named("PlainBlueFox", "Zeta", "up")).await?;
    let port = zeta.address.port();
    let pace = Pace { port, ..pace() };
    house.listen(VacuumConfig::default(), &server, pace).await?;
    let _speaker = speaker(&server, "up", "Zeta", "127.0.0.1").await?;
    house.until_it_is("vacuum.zeta", "docked").await?;
    house.until_it_is("vacuum.alfa", "unavailable").await?;
    assert_eq!(things_of(&house, "alfa").len(), 33);
    house.call("vacuum.start", "vacuum.zeta", json!({})).await?;
    zeta.order().await?;

    let mut alfa = TestRobot::start(named(ROBBIE, "Alfa", "up")).await?;
    house.vacuums()?.found(robot_at(&alfa)?.address).await;
    house.until_it_is("vacuum.alfa", "docked").await?;
    house.call("vacuum.start", "vacuum.alfa", json!({})).await?;
    alfa.order().await?;
    assert_eq!(house.state("vacuum.zeta").as_deref(), Some("docked"));
    assert_eq!(zeta.orders_so_far(), []);
    house.stop().await
}

/// The same for one that is there already when it gets the name. Nothing of the
/// old one is removed.
#[tokio::test]
async fn a_robot_that_gets_the_name_of_one_that_is_away() -> TestResult {
    let server = server();
    let mut house = without_alfa(&server).await?;
    house.home.entities().rename("vacuum.alfa", Some("Oldie"))?;
    let mut answers = named("PlainBlueFox", "Zeta", "up");
    let interface = answers.insert(MQTT.to_owned(), robbie()[MQTT].clone());
    let zeta = TestRobot::start(answers).await?;
    let port = zeta.address.port();
    let pace = Pace { port, ..pace() };
    house.listen(with_robot(&zeta)?, &server, pace).await?;
    house.until_it_is("switch.zeta_quiet_time", "on").await?;
    zeta.answers(MQTT, interface.ok_or("no interface")?);
    let asked = zeta.times(MQTT);
    let speaker = speaker(&server, "up", "Zeta", "127.0.0.1").await?;
    house
        .until("it is asked", |_| zeta.times(MQTT) > asked)
        .await?;
    house.until_it_is("vacuum.alfa", "unavailable").await?;
    speaker.says("BatteryStateAttribute/level", "44").await?;
    zeta.switch_off().await;
    house.until_it_is("sensor.zeta_battery", "44").await?;
    assert_eq!(house.state("vacuum.alfa").as_deref(), Some("unavailable"));
    assert_eq!(things_of(&house, "alfa").len(), 33);
    let alfa = house.home.states().get("vacuum.alfa").ok_or("no Alfa")?;
    assert_eq!(alfa.name(), "Oldie");
    assert_eq!(house.home.devices().list().len(), 2);
    house.stop().await
}

/// A robot was found through the broker, and then gets another name there. It is
/// the same one when its connection has ended.
#[tokio::test]
async fn a_found_robot_that_has_another_name_now() -> TestResult {
    let server = server();
    let robot = TestRobot::start(named(ROBBIE, "Robbie", "up")).await?;
    let port = robot.address.port();
    let mut house = House::empty()?;
    let pace = Pace { port, ..pace() };
    house.listen(VacuumConfig::default(), &server, pace).await?;
    let _speaker = speaker(&server, "up", "Robbie", "127.0.0.1").await?;
    house.until_it_is("switch.robbie_quiet_time", "on").await?;
    robot.answers(MQTT, robbie_with_broker("cellar")[MQTT].clone());
    let stream = "robot/state/attributes/sse";
    let opened = robot.times(stream);
    robot.hangs_up();
    house
        .until("it is connected again", |house| {
            let quiet = house.state("switch.robbie_quiet_time");
            robot.times(stream) > opened && quiet.as_deref() == Some("on")
        })
        .await?;
    house.stop().await
}

/// Two robots exchange their names, one after the other. For a moment both have
/// the same one.
#[tokio::test]
async fn two_robots_exchange_their_names() -> TestResult {
    let server = server();
    let (mut alfa, zeta) = TestRobot::start_two(
        named(ROBBIE, "Alfa", "up"),
        named("PlainBlueFox", "Zeta", "down"),
    )
    .await?;
    let port = alfa.address.port();
    let mut up = speaker(&server, "up", "Alfa", "127.0.0.1").await?;
    let mut down = speaker(&server, "down", "Zeta", "127.0.0.2").await?;
    let config = VacuumConfig {
        robots: vec![robot_at(&alfa)?, robot_at(&zeta)?],
        ..VacuumConfig::default()
    };
    let mut house = House::empty()?;
    house
        .listen(config, &server, Pace { port, ..pace() })
        .await?;
    house.until_it_is("switch.alfa_quiet_time", "on").await?;
    house.until_it_is("switch.zeta_quiet_time", "on").await?;

    let stream = "robot/state/attributes/sse";
    let opened = [alfa.times(stream), zeta.times(stream)];
    alfa.answers(MQTT, robbie_with_broker("down")[MQTT].clone());
    let asked = alfa.times(MQTT);
    down.introduces_itself("Alfa", "127.0.0.1").await?;
    house
        .until("Alfa is asked", |_| alfa.times(MQTT) > asked)
        .await?;
    zeta.answers(MQTT, robbie_with_broker("up")[MQTT].clone());
    let asked = zeta.times(MQTT);
    up.introduces_itself("Zeta", "127.0.0.2").await?;
    house
        .until("Zeta is asked", |_| zeta.times(MQTT) > asked)
        .await?;

    // Nobody had to connect anew for that.
    assert_eq!([alfa.times(stream), zeta.times(stream)], opened);
    assert_eq!(alfa.orders_so_far(), []);
    alfa.switch_off().await;
    house
        .until_it_is("switch.alfa_quiet_time", "unavailable")
        .await?;
    house.until_it_is("vacuum.alfa", "docked").await?;
    house.call("vacuum.start", "vacuum.alfa", json!({})).await?;
    assert_eq!(down.order().await?.1, "START");
    zeta.switch_off().await;
    house
        .until_it_is("switch.zeta_quiet_time", "unavailable")
        .await?;
    house.until_it_is("vacuum.zeta", "docked").await?;
    house.call("vacuum.pause", "vacuum.zeta", json!({})).await?;
    assert_eq!(up.order().await?.1, "PAUSE");
    house.stop().await
}

/// Alfa was `up` once and is `cellar` now. A new robot is `up`, and nobody has
/// written down the password of its page.
#[tokio::test]
async fn a_name_that_its_robot_has_given_up() -> TestResult {
    for is_broker_first in [true, false] {
        let server = server();
        let mut house = without_alfa(&server).await?;
        let alfa = TestRobot::start(named(ROBBIE, "Alfa", "cellar")).await?;
        let mut config = VacuumConfig::default();
        if is_broker_first {
            house.listen(config, &server, pace()).await?;
        } else {
            config = with_robot(&alfa)?;
            house.listen(config, &server, pace()).await?;
            house.until_it_is("switch.alfa_quiet_time", "on").await?;
        }
        let mut neo = speaker(&server, "up", "Neo", "").await?;
        if is_broker_first {
            // Nobody can know better yet.
            house.until_it_is("vacuum.alfa", "docked").await?;
            house.vacuums()?.found(robot_at(&alfa)?.address).await;
            house.until_it_is("switch.alfa_quiet_time", "on").await?;
        }
        house.until_it_is("vacuum.neo", "docked").await?;
        assert_eq!(house.state("vacuum.alfa").as_deref(), Some("docked"));
        assert_eq!(house.home.devices().list().len(), 2);
        alfa.switch_off().await;
        house.until_it_is("vacuum.alfa", "unavailable").await?;
        house.call("vacuum.start", "vacuum.neo", json!({})).await?;
        assert_eq!(neo.order().await?.1, "START");
        house.stop().await?;
    }
    Ok(())
}

/// Somebody has to say which robot it is, and reads how. It is said once, and
/// not as long as the home may find out by itself.
#[tokio::test]
async fn a_person_hears_of_a_robot_that_cannot_be_told() -> TestResult {
    let (log, _listening) = super::support::Log::listen();
    let server = server();
    let (house, _alfa, zeta) = two_with_one_name(&server).await?;
    let mut house = house.restart().await?;
    let speaker = speaker(&server, "upstairs", "Zeta", "").await?;
    let patience = Duration::from_millis(300);
    let begin = std::time::Instant::now();
    house
        .listen(
            VacuumConfig::default(),
            &server,
            Pace { patience, ..pace() },
        )
        .await?;
    let lines = || {
        let lines = log.lines().into_iter();
        let ours = lines.filter(|line| line.contains("cannot tell which one"));
        ours.collect::<Vec<_>>()
    };
    house.until("it is said", |_| !lines().is_empty()).await?;
    assert!(begin.elapsed() >= patience);
    for word in ["`upstairs`", "`robots`", "`valetudo`", "`password`"] {
        assert!(lines()[0].contains(word), "{:?}", lines());
    }
    speaker.says("BatteryStateAttribute/level", "44").await?;
    tokio::time::sleep(patience * 2).await;
    assert_eq!(lines().len(), 1);
    // It becomes clear by the other one, without another word of this one.
    house.vacuums()?.found(robot_at(&zeta)?.address).await;
    house.until_it_is("vacuum.zeta", "docked").await?;
    zeta.switch_off().await;
    house.until_it_is("sensor.zeta_battery", "44").await?;
    house.stop().await
}

/// Nobody listens to what is no robot any more when its place is needed.
#[tokio::test]
async fn what_has_lost_its_place_is_not_listened_to() -> TestResult {
    let server = server();
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    let robot = Speaker::start(&server, &robbies_topic()).await?;
    robot.says_everything().await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let others = server.local_client("others").await?;
    let publisher = others.publisher();
    let status = |number: u8| format!("valetudo/other{number}/StatusStateAttribute/status");
    let mut is_heard = [false; 2];
    for number in 0..40 {
        for (word, payload) in [
            ("$nodes", "StatusStateAttribute"),
            ("$implementation", "Other"),
        ] {
            let topic = format!("valetudo/other{number}/{word}");
            publisher
                .publish_retained(&topic, payload, QoS::AtMostOnce)
                .await?;
        }
        let level = number.to_string();
        robot
            .says("BatteryStateAttribute/level", level.clone())
            .await?;
        house.until_it_is("sensor.robbie_battery", &level).await?;
        if number == 0 {
            is_heard[0] = publisher
                .publish(&status(0), "docked", QoS::AtMostOnce)
                .await?
                == Accepted::ForSubscribers;
        }
    }
    is_heard[1] = publisher
        .publish(&status(0), "docked", QoS::AtMostOnce)
        .await?
        == Accepted::ForSubscribers;
    assert_eq!(is_heard, [true, false]);
    house.stop().await
}

/// Have `robot` say at its address that it is `topic` on the broker, and wait
/// until the home has asked it for everything again.
async fn becomes(robot: &TestRobot, house: &House, topic: &str, quiet: &str) -> TestResult {
    robot.answers(MQTT, robbie_with_broker(topic)[MQTT].clone());
    let events = "events";
    let asked = robot.times(events);
    robot.hangs_up();
    house
        .until("it is connected again", |house| {
            robot.times(events) > asked && house.state(quiet).as_deref() == Some("on")
        })
        .await
}

/// What the page of Alfa shows changes, and the home has heard of it.
async fn alfa_says(robot: &TestRobot, house: &House, level: u8) -> TestResult {
    let list = super::flat::with(
        &super::flat::attributes(),
        super::flat::battery(level, "charged"),
    );
    robot.becomes(list).await?;
    house
        .until_it_is("sensor.alfa_battery", &level.to_string())
        .await
}

/// The one that tells a test how far the home has heard the broker: what comes
/// before a word of it has been heard when that word is there.
struct Last(Speaker);

impl Last {
    async fn start(server: &Server) -> Result<Self, TestError> {
        Ok(Self(speaker(server, "zz", "Last", "").await?))
    }

    async fn is_heard(&self, house: &House, level: u8) -> TestResult {
        let level = level.to_string();
        self.0
            .says("BatteryStateAttribute/level", level.clone())
            .await?;
        house.until_it_is("sensor.last_battery", &level).await
    }
}

/// Alfa and Zeta are one robot each, and nothing of a third one is there.
fn are_two(house: &House) {
    let things = ["alfa", "zeta", "last"].map(|name| things_of(house, name).len());
    assert_eq!((things[0], things[1]), (33, 33));
    assert_eq!(house.shown().len(), things.iter().sum::<usize>());
    assert_eq!(house.home.devices().list().len(), 3);
}

/// Alfa was on the broker before anybody knew his address, so the home knows
/// him by the name he had there first. He has another one now, and Zeta has his.
/// Nobody has written down the password of her page.
#[tokio::test]
async fn the_first_name_of_a_robot_goes_to_another_one() -> TestResult {
    for (first, is_page_away) in [("up", false), ("attic", true)] {
        let server = server();
        let alfa_first = speaker(&server, first, "Alfa", "").await?;
        let mut house = House::empty()?;
        house
            .listen(VacuumConfig::default(), &server, pace())
            .await?;
        house.until_it_is("vacuum.alfa", "docked").await?;
        let alfa = TestRobot::start(named(ROBBIE, "Alfa", first)).await?;
        house.vacuums()?.found(robot_at(&alfa)?.address).await;
        house.until_it_is("switch.alfa_quiet_time", "on").await?;
        alfa_first.says("$state", "disconnected").await?;
        becomes(&alfa, &house, "cellar", "switch.alfa_quiet_time").await?;
        let mut cellar = speaker(&server, "cellar", "Alfa", "").await?;
        cellar.says("BatteryStateAttribute/level", "44").await?;
        let mut alfa = Some(alfa);
        if is_page_away {
            if let Some(alfa) = alfa.take() {
                alfa.switch_off().await;
            }
            house.until_it_is("sensor.alfa_battery", "44").await?;
        }

        let mut zeta = alfa_first;
        zeta.introduces_itself("Zeta", "").await?;
        house.until_it_is("vacuum.zeta", "docked").await?;
        assert_eq!(house.home.devices().list().len(), 2, "{first}");
        house.call("vacuum.start", "vacuum.zeta", json!({})).await?;
        assert_eq!(zeta.order().await?.1, "START");
        if let Some(alfa) = alfa.take() {
            alfa.switch_off().await;
            house.until_it_is("sensor.alfa_battery", "44").await?;
        }
        house.call("vacuum.pause", "vacuum.alfa", json!({})).await?;
        assert_eq!(cellar.order().await?.1, "PAUSE");
        cellar.says("$state", "lost").await?;
        house.until_it_is("vacuum.alfa", "unavailable").await?;
        assert_eq!(house.state("vacuum.zeta").as_deref(), Some("docked"));

        // She is the same one after a start, and when her page can be asked.
        let mut house = house.restart().await?;
        let alfa = TestRobot::start(named(ROBBIE, "Alfa", "cellar")).await?;
        house.listen(with_robot(&alfa)?, &server, pace()).await?;
        house.until_it_is("switch.alfa_quiet_time", "on").await?;
        house.until_it_is("vacuum.zeta", "docked").await?;
        let page = TestRobot::start(named("PlainBlueFox", "Zeta", first)).await?;
        house.vacuums()?.found(robot_at(&page)?.address).await;
        house.until_it_is("switch.zeta_quiet_time", "on").await?;
        assert_eq!(count(&house), (66, 2), "{first}");
        house.stop().await?;
    }
    Ok(())
}

/// Alfa has got another name on the broker while the home was off. The broker is
/// heard before his page.
#[tokio::test]
async fn a_robot_with_another_name_after_a_start() -> TestResult {
    let server = server();
    let mut house = without_alfa(&server).await?;
    let _speaker = speaker(&server, "cellar", "Alfa", "").await?;
    let alfa = TestRobot::start(named(ROBBIE, "Alfa", "cellar")).await?;
    for _ in 0..2 {
        house
            .listen(VacuumConfig::default(), &server, pace())
            .await?;
        house
            .until("it is there", |house| {
                let shown = house.shown();
                let mut shown = shown.iter();
                shown.any(|(id, state)| id.starts_with("vacuum.") && state == "docked")
            })
            .await?;
        house.vacuums()?.found(robot_at(&alfa)?.address).await;
        house.until_it_is("switch.alfa_quiet_time", "on").await?;
        house
            .until("there is one", |house| count(house) == (33, 1))
            .await?;
        house = house.restart().await?;
    }
    house.stop().await
}

/// A robot is there for a moment under a name that is new to the home. Neo, who
/// has this name later, gets nothing of what was there.
#[tokio::test]
async fn nothing_is_left_of_a_robot_that_was_another_one() -> TestResult {
    let server = server();
    let mut house = without_alfa(&server).await?;
    let speaker = speaker(&server, "cellar", "Alfa", "").await?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    house.until_it_is("vacuum.alfa_2", "docked").await?;
    let alfa = TestRobot::start(named(ROBBIE, "Alfa", "cellar")).await?;
    house.vacuums()?.found(robot_at(&alfa)?.address).await;
    house
        .until("there is one", |house| {
            house.state("vacuum.alfa_2").is_none()
        })
        .await?;
    speaker.says("$state", "disconnected").await?;
    becomes(&alfa, &house, "down", "switch.alfa_quiet_time").await?;
    speaker.introduces_itself("Neo", "").await?;
    house.until_it_is("vacuum.neo", "docked").await?;
    assert_eq!(house.state("vacuum.alfa_2"), None);
    house.stop().await
}

/// Alfa and Zeta at two addresses, and each on the broker, by the names `up` and
/// `down`. They were on the broker first.
async fn two_on_the_broker(
    server: &Server,
) -> Result<(House, [TestRobot; 2], [Speaker; 2], Last), TestError> {
    let (alfa, zeta) = TestRobot::start_two(
        named(ROBBIE, "Alfa", "up"),
        named("PlainBlueFox", "Zeta", "down"),
    )
    .await?;
    let port = alfa.address.port();
    let up = speaker(server, "up", "Alfa", "127.0.0.1").await?;
    let down = speaker(server, "down", "Zeta", "127.0.0.2").await?;
    let last = Last::start(server).await?;
    let mut house = House::empty()?;
    // Nobody is asked at port 9, so only the broker is heard.
    let nobody = Pace { port: 9, ..pace() };
    house
        .listen(VacuumConfig::default(), server, nobody)
        .await?;
    house.until_it_is("vacuum.alfa", "docked").await?;
    house.until_it_is("vacuum.zeta", "docked").await?;
    house.stop_vacuums().await?;
    let config = VacuumConfig {
        robots: vec![robot_at(&alfa)?, robot_at(&zeta)?],
        ..VacuumConfig::default()
    };
    house
        .listen(config, server, Pace { port, ..pace() })
        .await?;
    house.until_it_is("switch.alfa_quiet_time", "on").await?;
    house.until_it_is("switch.zeta_quiet_time", "on").await?;
    last.is_heard(&house, 1).await?;
    Ok((house, [alfa, zeta], [up, down], last))
}

/// Somebody has Alfa leave the broker, and Zeta gets his name. Nobody asks Alfa
/// again, and what he has said about the broker is old.
#[tokio::test]
async fn a_robot_that_has_left_the_broker_takes_nothing_from_another() -> TestResult {
    for is_her_page_away in [false, true] {
        let server = server();
        let (house, [alfa, zeta], [mut up, down], last) = two_on_the_broker(&server).await?;
        up.says("$state", "disconnected").await?;
        down.says("$state", "disconnected").await?;
        zeta.answers(MQTT, robbie_with_broker("up")[MQTT].clone());
        let asked = zeta.times(MQTT);
        up.introduces_itself("Zeta", "127.0.0.2").await?;
        up.says("BatteryStateAttribute/level", "77").await?;
        house
            .until("Zeta is asked", |_| zeta.times(MQTT) > asked)
            .await?;
        last.is_heard(&house, 2).await?;
        let mut zeta = Some(zeta);
        if is_her_page_away {
            if let Some(zeta) = zeta.take() {
                zeta.switch_off().await;
            }
            house.until_it_is("sensor.zeta_battery", "77").await?;
        }
        for level in [51, 52] {
            alfa_says(&alfa, &house, level).await?;
        }
        alfa.switch_off().await;
        house.until_it_is("vacuum.alfa", "unavailable").await?;
        if let Some(zeta) = zeta.take() {
            zeta.switch_off().await;
        }
        house.until_it_is("sensor.zeta_battery", "77").await?;
        house.call("vacuum.start", "vacuum.zeta", json!({})).await?;
        assert_eq!(up.order().await?.1, "START");
        assert_eq!(house.state("vacuum.alfa").as_deref(), Some("unavailable"));
        are_two(&house);
        house.stop().await?;
    }
    Ok(())
}

/// Two exchange their names, and the page of Zeta cannot say its new one.
#[tokio::test]
async fn two_exchange_their_names_and_one_does_not_say_so() -> TestResult {
    let server = server();
    let (house, [alfa, zeta], [mut up, mut down], last) = two_on_the_broker(&server).await?;
    zeta.goes_wrong(MQTT, super::robot::Wrong::Refuses(500, "not now"));
    alfa.answers(MQTT, robbie_with_broker("down")[MQTT].clone());
    let asked = [alfa.times(MQTT), zeta.times(MQTT)];
    down.introduces_itself("Alfa", "127.0.0.1").await?;
    up.introduces_itself("Zeta", "127.0.0.2").await?;
    down.says("BatteryStateAttribute/level", "66").await?;
    up.says("BatteryStateAttribute/level", "77").await?;
    house
        .until("both are asked", |_| {
            alfa.times(MQTT) > asked[0] && zeta.times(MQTT) > asked[1]
        })
        .await?;
    last.is_heard(&house, 2).await?;
    // Both pages go on talking, and Zeta's says her old name with everything.
    for level in [51, 52] {
        let attributes = super::flat::with(
            &super::flat::attributes(),
            super::flat::battery(level, "charged"),
        );
        zeta.becomes(attributes).await?;
        house
            .until_it_is("sensor.zeta_battery", &level.to_string())
            .await?;
        alfa_says(&alfa, &house, level).await?;
    }
    alfa.switch_off().await;
    house.until_it_is("sensor.alfa_battery", "66").await?;
    zeta.switch_off().await;
    house.until_it_is("sensor.zeta_battery", "77").await?;
    house.call("vacuum.start", "vacuum.alfa", json!({})).await?;
    assert_eq!(down.order().await?.1, "START");
    house.call("vacuum.pause", "vacuum.zeta", json!({})).await?;
    assert_eq!(up.order().await?.1, "PAUSE");
    are_two(&house);
    // Also when Alfa, who had her name before, is nowhere any more.
    down.says("$state", "lost").await?;
    house.until_it_is("vacuum.alfa", "unavailable").await?;
    up.says("BatteryStateAttribute/level", "78").await?;
    house.until_it_is("sensor.zeta_battery", "78").await?;
    house.stop().await
}

/// Zeta has the old name of Alfa. The broker is heard first, and the home takes
/// her for him; then her page answers, at the address that she has said, and
/// cannot say what she is called on the broker.
#[tokio::test]
async fn a_robot_is_at_the_address_that_it_says() -> TestResult {
    let server = server();
    let mut house = without_alfa(&server).await?;
    let mut answers = named("PlainBlueFox", "Zeta", "up");
    answers.remove(MQTT);
    let zeta = TestRobot::start(answers).await?;
    let mut up = speaker(&server, "up", "Zeta", "127.0.0.1").await?;
    up.says("BatteryStateAttribute/level", "77").await?;
    // Nobody is asked at port 9.
    let nobody = Pace { port: 9, ..pace() };
    house
        .listen(VacuumConfig::default(), &server, nobody)
        .await?;
    // Nobody can know better yet.
    house.until_it_is("sensor.alfa_battery", "77").await?;
    house.vacuums()?.found(robot_at(&zeta)?.address).await;
    house.until_it_is("switch.zeta_quiet_time", "on").await?;
    house.until_it_is("vacuum.alfa", "unavailable").await?;
    zeta.switch_off().await;
    house.until_it_is("sensor.zeta_battery", "77").await?;
    house.call("vacuum.start", "vacuum.zeta", json!({})).await?;
    assert_eq!(up.order().await?.1, "START");
    house.stop().await
}

/// The broker keeps what a robot has said by its old name, and that it is there.
/// When the page is away, it is asked by the name it has now.
#[tokio::test]
async fn a_robot_that_is_there_by_its_old_name_too() -> TestResult {
    let server = server();
    let robot = TestRobot::start(named(ROBBIE, "Robbie", "cellar")).await?;
    // Heard first on the broker, it would be two in a new home.
    let mut house = House::empty()?;
    let port = robot.address.port();
    house
        .listen(with_robot(&robot)?, &server, Pace { port, ..pace() })
        .await?;
    house.until_it_is("switch.robbie_quiet_time", "on").await?;
    let _old = speaker(&server, "attic", "Robbie", "127.0.0.1").await?;
    let mut now = speaker(&server, "cellar", "Robbie", "127.0.0.1").await?;
    now.says("BatteryStateAttribute/level", "44").await?;
    let last = Last::start(&server).await?;
    last.is_heard(&house, 1).await?;
    let attributes = super::flat::with(
        &super::flat::attributes(),
        super::flat::battery(51, "charged"),
    );
    robot.becomes(attributes).await?;
    house.until_it_is("sensor.robbie_battery", "51").await?;
    assert_eq!(count(&house).1, 2);
    robot.switch_off().await;
    house.until_it_is("sensor.robbie_battery", "44").await?;
    house
        .call("vacuum.start", "vacuum.robbie", json!({}))
        .await?;
    assert_eq!(now.order().await?.1, "START");
    house.stop().await
}

/// Names on the broker that do not say what they are.
async fn say_nothing(client: &LocalClient, numbers: std::ops::Range<u8>) -> TestResult {
    for number in numbers {
        for (word, payload) in [("$state", "ready"), ("$nodes", "MapData"), ("$name", "a")] {
            let topic = format!("valetudo/a{number}/{word}");
            let publisher = client.publisher();
            publisher
                .publish_retained(&topic, payload, QoS::AtLeastOnce)
                .await?;
        }
    }
    Ok(())
}

/// There are more names on the broker than there is room for robots, and none of
/// them says what it is. They are there before the robot, and some more come
/// while it introduces itself.
#[tokio::test]
async fn names_that_say_nothing_take_no_place() -> TestResult {
    let server = server();
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    let first = speaker(&server, "first", "First", "").await?;
    house.until_it_is("vacuum.first", "docked").await?;
    let others = server.local_client("others").await?;
    say_nothing(&others, 0..100).await?;
    // Everything before this has been heard.
    first.says("BatteryStateAttribute/level", "44").await?;
    house.until_it_is("sensor.first_battery", "44").await?;
    let robot = Speaker::start(&server, "valetudo/robbie").await?;
    robot.says("$name", "Robbie").await?;
    robot.says("$state", "init").await?;
    say_nothing(&others, 100..200).await?;
    for (below, payload) in robbie_on_a_broker() {
        if below != "$name" {
            robot.says(&below, payload).await?;
        }
    }
    house.until_it_is("vacuum.robbie", "docked").await?;
    assert_eq!(house.home.devices().list().len(), 2);
    house.stop().await
}

/// In a home from before, Alfa and Zeta are one device, so nobody can say which
/// id is his. Neo gets the name that he had. Nothing of Alfa is removed.
#[tokio::test]
async fn a_robot_that_shares_a_device_stays() -> TestResult {
    let server = server();
    let house = House::empty()?;
    let identifiers = [
        ("mqtt", "upstairs"),
        ("valetudo", "PlainBlueFox"),
        ("valetudo", ROBBIE),
    ];
    let identifiers = identifiers.map(|(kind, id)| (kind.to_owned(), id.to_owned()));
    for (id, name) in [("upstairs", "Alfa"), ("PlainBlueFox", "Zeta")] {
        let robot = NewEntity {
            platform: "valetudo".to_owned(),
            unique_id: id.to_owned(),
            domain: "vacuum".to_owned(),
            name: name.to_owned(),
            device: Some(DeviceInfo {
                identifiers: identifiers.to_vec(),
                ..DeviceInfo::default()
            }),
        };
        house.home.add(robot, None)?;
    }
    house.home.entities().rename("vacuum.alfa", Some("Oldie"))?;
    let mut house = house.restart().await?;
    let zeta = TestRobot::start(named("PlainBlueFox", "Zeta", "cellar")).await?;
    let neo = TestRobot::start(named("WarmGreenOwl", "Neo", "attic")).await?;
    let config = VacuumConfig {
        robots: vec![robot_at(&zeta)?, robot_at(&neo)?],
        ..VacuumConfig::default()
    };
    house.listen(config, &server, pace()).await?;
    house.until_it_is("switch.zeta_quiet_time", "on").await?;
    house.until_it_is("switch.neo_quiet_time", "on").await?;
    let _speaker = speaker(&server, "upstairs", "Neo", "").await?;
    // Nobody can know better yet.
    house.until_it_is("vacuum.alfa", "docked").await?;
    becomes(&neo, &house, "upstairs", "switch.neo_quiet_time").await?;
    house
        .until("Alfa is away", |house| {
            house.state("vacuum.alfa").as_deref() != Some("docked")
        })
        .await?;
    let alfa = house.home.states().get("vacuum.alfa").ok_or("no Alfa")?;
    assert_eq!(
        (alfa.state.as_str(), alfa.name()),
        ("unavailable", "Oldie".into())
    );
    house.stop().await
}

/// Two robots have one address and two ports, behind a box that passes on. The
/// address does not say then which of them it is, and the name does.
#[tokio::test]
async fn two_robots_at_one_address() -> TestResult {
    let server = server();
    let alfa = TestRobot::start(named(ROBBIE, "Alfa", "up")).await?;
    let zeta = TestRobot::start(named("PlainBlueFox", "Zeta", "down")).await?;
    let up = speaker(&server, "up", "Alfa", "127.0.0.1").await?;
    let down = speaker(&server, "down", "Zeta", "127.0.0.1").await?;
    let last = Last::start(&server).await?;
    let config = VacuumConfig {
        robots: vec![robot_at(&alfa)?, robot_at(&zeta)?],
        ..VacuumConfig::default()
    };
    let mut house = House::empty()?;
    house.listen(config, &server, pace()).await?;
    house.until_it_is("switch.alfa_quiet_time", "on").await?;
    house.until_it_is("switch.zeta_quiet_time", "on").await?;
    last.is_heard(&house, 1).await?;
    // They exchange their names.
    becomes(&alfa, &house, "down", "switch.alfa_quiet_time").await?;
    becomes(&zeta, &house, "up", "switch.zeta_quiet_time").await?;
    alfa_says(&alfa, &house, 51).await?;
    down.says("BatteryStateAttribute/level", "66").await?;
    up.says("BatteryStateAttribute/level", "77").await?;
    last.is_heard(&house, 2).await?;
    alfa.switch_off().await;
    zeta.switch_off().await;
    house.until_it_is("sensor.alfa_battery", "66").await?;
    house.until_it_is("sensor.zeta_battery", "77").await?;
    are_two(&house);
    house.stop().await
}

/// The home knows Zeta by the broker alone, as if nobody had written down the
/// password of her page. She was switched off, and Alfa has got her address. When
/// she is back, the broker has the old one until she says where she is now. That
/// is so also if the home was started meanwhile.
#[tokio::test]
async fn an_address_from_before_says_nothing() -> TestResult {
    for (is_alfa_on_the_broker, is_started_again) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let server = server();
        let nobody = || Pace { port: 9, ..pace() };
        let mut down = speaker(&server, "down", "Zeta", "127.0.0.1").await?;
        let last = Last::start(&server).await?;
        let mut house = House::empty()?;
        house
            .listen(VacuumConfig::default(), &server, nobody())
            .await?;
        house.until_it_is("vacuum.zeta", "docked").await?;
        let entities = house.home.entities();
        entities.rename("vacuum.zeta", Some("Helper"))?;
        down.says("$state", "lost").await?;
        house.until_it_is("vacuum.zeta", "unavailable").await?;
        if is_started_again {
            house = house.restart().await?;
            house
                .listen(VacuumConfig::default(), &server, nobody())
                .await?;
        }
        let mut answers = named(ROBBIE, "Alfa", "up");
        let up = if is_alfa_on_the_broker {
            Some(speaker(&server, "up", "Alfa", "127.0.0.1").await?)
        } else {
            answers.insert(MQTT.to_owned(), json!({"enabled": false}));
            None
        };
        let alfa = TestRobot::start(answers).await?;
        house.vacuums()?.found(robot_at(&alfa)?.address).await;
        house.until_it_is("switch.alfa_quiet_time", "on").await?;
        last.is_heard(&house, 1).await?;

        down.says("$state", "init").await?;
        down.says("$state", "ready").await?;
        house.until_it_is("vacuum.zeta", "docked").await?;
        last.is_heard(&house, 2).await?;
        down.says("WifiConfigurationCapability/ips", "127.0.0.2")
            .await?;
        down.says("BatteryStateAttribute/level", "33").await?;
        house.until_it_is("sensor.zeta_battery", "33").await?;
        let zeta = house.home.states().get("vacuum.zeta").ok_or("no Zeta")?;
        assert_eq!(zeta.name(), "Helper");
        drop(up);
        alfa.switch_off().await;
        house
            .until_it_is("switch.alfa_quiet_time", "unavailable")
            .await?;
        house.call("vacuum.start", "vacuum.zeta", json!({})).await?;
        assert_eq!(down.order().await?.1, "START");
        assert_ne!(house.state("sensor.alfa_battery").as_deref(), Some("33"));
        house.stop().await?;
    }
    Ok(())
}

/// The home has known a robot by the broker for long, and a person has given it
/// a name. Another one that says it has this name does not have it removed.
#[tokio::test]
async fn a_robot_from_before_keeps_its_things() -> TestResult {
    let server = server();
    let old = speaker(&server, "attic", "Oldie", "").await?;
    let last = Last::start(&server).await?;
    // Alfa is known by his name on the broker, which comes after that one.
    let alfa_first = speaker(&server, "up", "Alfa", "").await?;
    let mut house = House::empty()?;
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    house.until_it_is("vacuum.oldie", "docked").await?;
    house
        .home
        .entities()
        .rename("vacuum.oldie", Some("Rosie"))?;
    house.until_it_is("vacuum.alfa", "docked").await?;
    last.is_heard(&house, 1).await?;
    let things = things_of(&house, "oldie");
    let mut house = house.restart().await?;
    let alfa = TestRobot::start(named(ROBBIE, "Alfa", "up")).await?;
    house.listen(with_robot(&alfa)?, &server, pace()).await?;
    house.until_it_is("switch.alfa_quiet_time", "on").await?;
    house.until_it_is("vacuum.oldie", "docked").await?;
    alfa_first.says("$state", "disconnected").await?;
    last.is_heard(&house, 2).await?;
    becomes(&alfa, &house, "attic", "switch.alfa_quiet_time").await?;
    house.until_it_is("vacuum.oldie", "unavailable").await?;
    let is_as_it_was = |house: &House| -> TestResult {
        assert_eq!(things_of(house, "oldie"), things);
        assert_eq!(things_of(house, "alfa").len(), 33);
        assert_eq!(house.home.devices().list().len(), 3);
        let oldie = house.home.states().get("vacuum.oldie").ok_or("no Oldie")?;
        assert_eq!(
            (oldie.state.as_str(), &*oldie.name()),
            ("unavailable", "Rosie")
        );
        Ok(())
    };
    is_as_it_was(&house)?;
    // What the broker says is about Alfa from now on, also after a start.
    old.says("BatteryStateAttribute/level", "44").await?;
    let mut house = house.restart().await?;
    // Both have had the name, so nobody is taken for the other one as long as no
    // page answers.
    house
        .listen(VacuumConfig::default(), &server, pace())
        .await?;
    last.is_heard(&house, 4).await?;
    for id in ["vacuum.oldie", "vacuum.alfa"] {
        assert_eq!(house.state(id).as_deref(), Some("unavailable"), "{id}");
    }
    house.stop_vacuums().await?;
    house.listen(with_robot(&alfa)?, &server, pace()).await?;
    house.until_it_is("switch.alfa_quiet_time", "on").await?;
    last.is_heard(&house, 3).await?;
    alfa_says(&alfa, &house, 51).await?;
    is_as_it_was(&house)?;
    alfa.switch_off().await;
    house.until_it_is("sensor.alfa_battery", "44").await?;
    is_as_it_was(&house)?;

    // Alfa has given up the name, and the old one is back: each has its own
    // things and its own device.
    let mut house = house.restart().await?;
    let alfa = TestRobot::start(named(ROBBIE, "Alfa", "up")).await?;
    old.says("$state", "lost").await?;
    house.listen(with_robot(&alfa)?, &server, pace()).await?;
    house.until_it_is("switch.alfa_quiet_time", "on").await?;
    old.introduces_itself("Oldie", "").await?;
    house.until_it_is("vacuum.oldie", "docked").await?;
    assert_eq!(things_of(&house, "oldie"), things);
    assert_eq!(things_of(&house, "alfa").len(), 33);
    let device_of = |id: &str| house.home.entities().get(id).and_then(|one| one.device_id);
    assert_ne!(device_of("vacuum.oldie"), device_of("vacuum.alfa"));
    assert_eq!(house.home.devices().list().len(), 3);
    house.stop().await
}

/// What a person can do with a robot, by the id of its `vacuum`.
type Deed = fn(&Home, &str) -> TestResult;

fn device_of(home: &Home, id: &str) -> Result<String, TestError> {
    let entity = home.entities().get(id).ok_or("no entity")?;
    Ok(entity.device_id.ok_or("no device")?)
}

/// Robots are named on the day on which they are set up, and the home is not
/// started again for weeks. One that a person has named or put into a room stays
/// when another one gets its name on the broker. One that nobody has touched was
/// only a name.
#[tokio::test]
async fn a_robot_that_a_person_has_seen_to_keeps_its_things() -> TestResult {
    let deeds: [(&str, Option<Deed>); 5] = [
        ("nothing", None),
        (
            "a name",
            Some(|home, id| {
                home.entities().rename(id, Some("Rosie"))?;
                Ok(())
            }),
        ),
        (
            "a room",
            Some(|home, id| {
                let attic = home.areas().create("Attic")?;
                home.entities().set_area(id, Some(&attic.id))?;
                Ok(())
            }),
        ),
        (
            "a name for the device",
            Some(|home, id| {
                let device = device_of(home, id)?;
                home.devices().rename(&device, Some("Rosie"))?;
                Ok(())
            }),
        ),
        (
            "a room for the device",
            Some(|home, id| {
                let attic = home.areas().create("Attic")?;
                let device = device_of(home, id)?;
                home.devices().set_area(&device, Some(&attic.id))?;
                Ok(())
            }),
        ),
    ];
    for (what, deed) in deeds {
        let server = server();
        let old = speaker(&server, "attic", "Oldie", "").await?;
        let alfa_first = speaker(&server, "up", "Alfa", "").await?;
        let last = Last::start(&server).await?;
        let mut house = House::empty()?;
        house
            .listen(VacuumConfig::default(), &server, pace())
            .await?;
        house.until_it_is("vacuum.oldie", "docked").await?;
        let alfa = TestRobot::start(named(ROBBIE, "Alfa", "up")).await?;
        house.vacuums()?.found(robot_at(&alfa)?.address).await;
        house.until_it_is("switch.alfa_quiet_time", "on").await?;
        if let Some(deed) = deed {
            deed(&house.home, "vacuum.oldie")?;
        }
        let entry = || house.home.entities().get("vacuum.oldie");
        let device = || device_of(&house.home, "vacuum.oldie");
        let (things, before) = (things_of(&house, "oldie"), (entry(), device()?));
        let room = house.home.entities().area_of("vacuum.oldie");
        alfa_first.says("$state", "disconnected").await?;
        last.is_heard(&house, 1).await?;
        becomes(&alfa, &house, "attic", "switch.alfa_quiet_time").await?;
        if deed.is_none() {
            house
                .until("Oldie is gone", |house| {
                    things_of(house, "oldie").is_empty()
                })
                .await?;
            house.stop().await?;
            continue;
        }
        house.until_it_is("vacuum.oldie", "unavailable").await?;
        assert_eq!(things_of(&house, "oldie"), things, "{what}");
        assert_eq!((entry(), device()?), before, "{what}");
        assert_eq!(house.home.entities().area_of("vacuum.oldie"), room);
        // What the broker says by that name is about Alfa, who has it now.
        old.says("BatteryStateAttribute/level", "44").await?;
        last.is_heard(&house, 2).await?;
        assert_eq!(
            house.state("sensor.oldie_battery").as_deref(),
            Some("unavailable"),
            "{what}"
        );
        house.stop().await?;
    }
    Ok(())
}

/// A robot can introduce itself over MQTT as well, and is a device of that
/// platform then, known by the same name. That is the same robot and not another
/// one that has its name.
#[tokio::test]
async fn a_robot_that_introduces_itself_twice_is_one_device() -> TestResult {
    let server = server();
    let mut house = House::empty()?;
    let introduced = NewEntity {
        platform: "mqtt".to_owned(),
        unique_id: "up_battery".to_owned(),
        domain: "sensor".to_owned(),
        name: "Alfa Battery level".to_owned(),
        device: Some(DeviceInfo {
            identifiers: vec![("mqtt".to_owned(), "up".to_owned())],
            ..DeviceInfo::default()
        }),
    };
    let id = house.home.add_entity(introduced, None)?;
    let last = Last::start(&server).await?;
    let _alfa_there = speaker(&server, "up", "Alfa", "").await?;
    let alfa = TestRobot::start(named(ROBBIE, "Alfa", "up")).await?;
    house.listen(with_robot(&alfa)?, &server, pace()).await?;
    house.until_it_is("switch.alfa_quiet_time", "on").await?;
    last.is_heard(&house, 1).await?;
    let device = device_of(&house.home, "vacuum.alfa")?;
    assert_eq!(device, device_of(&house.home, &id)?);
    let device = house.home.devices().get(&device).ok_or("no device")?;
    let known: Vec<&str> = device.identifiers.iter().map(|(kind, _)| &**kind).collect();
    assert_eq!(known, ["mqtt", "valetudo"]);
    house.stop().await
}
