// SPDX-License-Identifier: Apache-2.0
//! Robots that talk to the household's broker, and robots that are seen both
//! ways.

use super::flat::{ROBBIE, map, robbie, robbie_on_a_broker};
use super::robot::TestRobot;
use super::support::{House, TestError, TestResult, pace, robot_at, with_robot, within};
use crate::valetudo::VacuumConfig;
use crate::valetudo::link::Pace;
use cave_home_hub::{DeviceInfo, NewEntity};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{LocalClient, Server};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use serde_json::{Value, json};
use std::io::Write;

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
    let shown = house.shown();
    let shown: Vec<(&str, &str)> = shown.iter().map(|(id, state)| (&**id, &**state)).collect();
    assert_eq!(shown, expected);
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
            count(house) == (29, 1)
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
        assert_eq!(count(&house), (29, 1), "{name} {is_broker_first}");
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
        assert_eq!(count(&house), (29, 1), "{is_broker_first}");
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
        .until("there is one", |house| count(house) == (29, 1))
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
    assert_eq!(count(&house), (29, 1));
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
        .until("it is one", |house| count(house) == (29, 1))
        .await?;
    assert_eq!(robot.times(stream), opened);
    robot.switch_off().await;
    house
        .until_it_is("switch.robbie_quiet_time", "unavailable")
        .await?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    assert_eq!(count(&house), (29, 1));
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
    let long = format!("9{}", " ".repeat(60_000));
    talker.says("BatteryStateAttribute/level", long).await?;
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
