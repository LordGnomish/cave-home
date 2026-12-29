// SPDX-License-Identifier: Apache-2.0
//! A garage door with an `OpenGarage`.

use crate::opengarage::{KEY, OpenGarage};
use crate::support::{
    Scratch, TestError, TestResult, attribute, call, home_in, refused, state, until, within,
};
use cave_home_cover::garage::{Garage, GarageConfig, GarageStatus, Key, Pace};
use cave_home_hub::Home;
use serde_json::{Value, json};
use std::time::Duration;

const ID: &str = "cover.garage_door";
const PROBLEM: &str = "binary_sensor.garage_door_problem";
const CLOSE: &str = "POST /cc dkey=example%26key&close=1";
const OPEN: &str = "POST /cc dkey=example%26key&open=1";

struct House {
    device: OpenGarage,
    home: Home,
    garage: Garage,
    _folder: Scratch,
}

fn config(device: &OpenGarage) -> Result<GarageConfig, TestError> {
    let key = Key::new(KEY).ok_or("no key")?;
    Ok(GarageConfig {
        port: device.address.port(),
        name: Some("Garage door".to_owned()),
        pace: Pace {
            ask: Duration::from_millis(20),
            ask_soon: Duration::from_millis(10),
            longest_pause: Duration::from_millis(100),
            ..Pace::default()
        },
        ..GarageConfig::new(device.address.ip().to_string(), key)
    })
}

impl House {
    async fn start() -> Result<Self, TestError> {
        Self::set_up(|_| {}).await
    }

    async fn set_up(change: impl FnOnce(&mut GarageConfig)) -> Result<Self, TestError> {
        let device = OpenGarage::start().await?;
        let folder = Scratch::new()?;
        let home = home_in(&folder)?;
        let mut config = config(&device)?;
        change(&mut config);
        let garage = Garage::start(&config, &home)?;
        let house = Self {
            device,
            home,
            garage,
            _folder: folder,
        };
        house.until_it_is(GarageStatus::Connected).await?;
        Ok(house)
    }

    async fn until_it_is(&self, status: GarageStatus) -> TestResult {
        until(&self.home, &format!("it is {status:?}"), || {
            self.garage.status() == status
        })
        .await
    }

    async fn until_state(&self, id: &str, expected: &str) -> TestResult {
        until(&self.home, &format!("{id} is {expected}"), || {
            state(&self.home, id) == expected
        })
        .await
    }

    async fn wants(&self, service: &str) -> TestResult {
        call(&self.home, service, ID, Value::Null).await
    }

    async fn stop(self) -> TestResult {
        within(self.garage.stop()).await?;
        within(self.home.stop()).await??;
        Ok(())
    }
}

#[tokio::test]
async fn the_door_the_car_and_the_air_are_in_the_home() -> TestResult {
    let house = House::start().await?;
    for (id, expected, class) in [
        (ID, "closed", json!("garage")),
        (PROBLEM, "off", json!("problem")),
        ("binary_sensor.garage_door_vehicle", "on", Value::Null),
        ("sensor.garage_door_distance", "23", json!("distance")),
        (
            "sensor.garage_door_signal_strength",
            "-61",
            json!("signal_strength"),
        ),
        (
            "sensor.garage_door_temperature",
            "11.5",
            json!("temperature"),
        ),
        ("sensor.garage_door_humidity", "60", json!("humidity")),
    ] {
        assert_eq!(state(&house.home, id), expected, "{id}");
        assert_eq!(attribute(&house.home, id, "device_class"), class, "{id}");
    }
    // It opens and closes, and no more.
    assert_eq!(attribute(&house.home, ID, "supported_features"), json!(3));
    let devices = house.home.devices().list();
    assert_eq!(devices[0].sw_version, Some("1.2.7".to_owned()));
    let position = || attribute(&house.home, ID, "current_position");
    assert_eq!(position(), json!(0));
    // Somebody drives away and leaves the door open.
    house.device.is("vehicle", 0);
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    assert_eq!(position(), json!(100));
    // It has stopped somewhere, and nobody knows where.
    house.device.is("door", 2);
    until(&house.home, "nobody knows where", || position().is_null()).await?;
    assert_eq!(state(&house.home, ID), "open");
    house
        .until_state("binary_sensor.garage_door_vehicle", "off")
        .await?;
    house.device.is("door", 5);
    house.until_state(ID, "unknown").await?;
    assert_eq!(house.device.orders(), [""; 0]);
    house.stop().await
}

#[tokio::test]
async fn a_device_without_a_name_and_without_more_sensors() -> TestResult {
    let device = OpenGarage::start().await?;
    for name in ["name", "temp", "humid"] {
        device.forgets(name);
    }
    device.is("vehicle", 3);
    let folder = Scratch::new()?;
    let home = home_in(&folder)?;
    let config = GarageConfig {
        name: None,
        ..config(&device)?
    };
    let garage = Garage::start(&config, &home)?;
    until(&home, "the door is there", || state(&home, ID) == "closed").await?;
    assert_eq!(home.entities().list().len(), 4);
    within(garage.stop()).await?;
    assert_eq!(state(&home, ID), "unavailable");
    within(home.stop()).await??;
    Ok(())
}

#[tokio::test]
async fn the_door_opens_and_closes() -> TestResult {
    let house = House::start().await?;
    // Not about the way: the device says that it is clear.
    house.device.is("obstruct", 0);
    house.wants("cover.open_cover").await?;
    house.until_state(ID, "opening").await?;
    // Two people at once: a second order could stop it.
    house.wants("cover.open_cover").await?;
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("moves at the moment"), "{said}");
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    // It is open already.
    house.wants("cover.open_cover").await?;
    house.wants("cover.close_cover").await?;
    house.until_state(ID, "closing").await?;
    house.device.is("door", 0);
    house.until_state(ID, "closed").await?;
    assert_eq!(house.device.orders(), [OPEN, CLOSE]);
    assert_eq!(state(&house.home, PROBLEM), "off");
    house.stop().await
}

/// Older software knows only one way to be asked.
#[tokio::test]
async fn an_older_device_is_asked_as_it_knows() -> TestResult {
    let house = House::start().await?;
    house.device.is("obstruct", 0);
    house.device.is("fwv", 126);
    house.wants("cover.open_cover").await?;
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.device.forgets("fwv");
    house.wants("cover.close_cover").await?;
    let expected = |word: &str| format!("GET /cc?dkey=example%26key&{word}=1");
    assert_eq!(house.device.orders(), [expected("open"), expected("close")]);
    house.stop().await
}

/// What the home knows can be some seconds old. It asks before it moves a door.
#[tokio::test]
async fn a_door_somebody_has_closed_by_hand_is_not_moved() -> TestResult {
    let house = House::set_up(|config| {
        config.pace.ask = Duration::from_secs(3600);
    })
    .await?;
    house.device.is("door", 1);
    house.wants("cover.open_cover").await?;
    assert_eq!(house.device.orders(), [""; 0]);
    house.stop().await
}

/// The device does not know where the door is: no order goes out, neither to
/// open nor to close, and each refusal says so.
#[tokio::test]
async fn a_device_that_does_not_know_where_the_door_is_gives_no_order() -> TestResult {
    let house = House::start().await?;
    // The door has gone stale.
    house.device.is("door", 0);
    house.device.is("door_valid", 0);
    house.until_state(ID, "unknown").await?;
    let said = refused(&house.home, "cover.open_cover", ID).await?;
    assert!(said.contains("does not know where the door is"), "{said}");
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("does not know where the door is"), "{said}");
    assert_eq!(house.device.orders(), [""; 0]);
    house.stop().await
}

/// Somebody opens the door at the wall and drives in. With the usual two wires
/// an order to close it would only stop it, or turn it round above the car.
#[tokio::test]
async fn a_door_that_somebody_else_moves_is_left_alone() -> TestResult {
    let house = House::start().await?;
    for (number, moves, other, same) in [
        (4, "opening", "cover.close_cover", "cover.open_cover"),
        (3, "closing", "cover.open_cover", "cover.close_cover"),
    ] {
        house.device.is("door", number);
        house.until_state(ID, moves).await?;
        let said = refused(&house.home, other, ID).await?;
        assert!(said.contains("moves at the moment"), "{said}");
        house.wants(same).await?;
    }
    assert_eq!(house.device.orders(), [""; 0]);
    // One that knows both ways can turn it.
    house.device.is("secv", 2);
    house.wants("cover.open_cover").await?;
    assert_eq!(house.device.orders(), [OPEN]);
    house.stop().await
}

/// One that can tell the door which way to go can turn it round.
#[tokio::test]
async fn a_door_that_knows_both_ways_can_be_turned() -> TestResult {
    let house = House::start().await?;
    house.device.is("obstruct", 0);
    house.device.is("secv", 2);
    house.wants("cover.open_cover").await?;
    house.device.is("door", 4);
    house.until_state(ID, "opening").await?;
    house.wants("cover.close_cover").await?;
    house.device.is("door", 3);
    house.until_state(ID, "closing").await?;
    house.device.is("door", 2);
    house.until_state(ID, "closing").await?;
    house.device.is("door", 0);
    house.until_state(ID, "closed").await?;
    assert_eq!(house.device.orders(), [OPEN, CLOSE]);
    house.stop().await
}

#[tokio::test]
async fn a_door_that_did_not_close_is_a_problem() -> TestResult {
    let house = House::set_up(|config| {
        config.pace.travel = Duration::from_millis(300);
    })
    .await?;
    house.device.is("obstruct", 0);
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.wants("cover.close_cover").await?;
    house.until_state(PROBLEM, "on").await?;
    assert_eq!(state(&house.home, ID), "open");
    assert_eq!(
        attribute(&house.home, PROBLEM, "reason"),
        json!("it was to close, and has not")
    );
    // Nobody gives the order again but a person.
    assert_eq!(house.device.orders(), [CLOSE]);
    house.device.is("door", 1);
    house.wants("cover.close_cover").await?;
    house.device.is("door", 0);
    house.until_state(PROBLEM, "off").await?;
    house.stop().await
}

#[tokio::test]
async fn something_in_the_way_is_said() -> TestResult {
    let house = House::start().await?;
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.device.is("obstruct", 0);
    house.wants("cover.close_cover").await?;
    house.device.is("obstruct", 1);
    house.until_state(PROBLEM, "on").await?;
    assert_eq!(
        attribute(&house.home, PROBLEM, "reason"),
        json!("it was to close, and has not: something is in its way")
    );
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("in the way"), "{said}");
    assert_eq!(house.device.orders(), [CLOSE]);
    house.stop().await
}

/// While the door closes, the way may become "not known". Nothing is said
/// until the door has arrived.
#[tokio::test]
async fn a_way_that_is_not_known_while_the_door_closes_says_nothing() -> TestResult {
    let house = House::start().await?;
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.device.is("obstruct", 0);
    house.wants("cover.close_cover").await?;
    assert_eq!(house.device.orders(), [CLOSE]);
    // The door is on its way down, and the way is not known any more. The
    // distance is the mark that the home has seen this answer.
    house.device.is("door", 3);
    house.device.is("obstruct", 7);
    house.device.is("dist", 42);
    house
        .until_state("sensor.garage_door_distance", "42")
        .await?;
    // Nothing is said while the door is still on its way.
    assert_eq!(state(&house.home, ID), "closing");
    assert_eq!(state(&house.home, PROBLEM), "off");
    assert!(attribute(&house.home, PROBLEM, "reason").is_null());
    // It arrives, and still nothing is said.
    house.device.is("door", 0);
    house.until_state(ID, "closed").await?;
    assert_eq!(state(&house.home, PROBLEM), "off");
    assert!(attribute(&house.home, PROBLEM, "reason").is_null());
    assert_eq!(house.device.orders(), [CLOSE]);
    house.stop().await
}

/// The device says the value does not count, and says 0: nobody knows whether
/// the way is clear, so no order to close goes out.
#[tokio::test]
async fn a_clear_value_that_does_not_count_is_not_known() -> TestResult {
    let house = House::start().await?;
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.device.is("obstruct", 0);
    house.device.is("obstruct_valid", 0);
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("cannot tell"), "{said}");
    assert!(!said.contains("in the way"), "{said}");
    assert_eq!(house.device.orders(), [""; 0]);
    house.stop().await
}

/// The device says the value does not count, and says 1.
#[tokio::test]
async fn a_blocked_value_that_does_not_count_is_not_known() -> TestResult {
    let house = House::start().await?;
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.device.is("obstruct", 1);
    house.device.is("obstruct_valid", 0);
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("cannot tell"), "{said}");
    assert!(!said.contains("in the way"), "{said}");
    assert_eq!(house.device.orders(), [""; 0]);
    house.stop().await
}

/// A value that is neither 0 nor 1 is no answer at all.
#[tokio::test]
async fn a_value_that_is_neither_zero_nor_one_is_not_known() -> TestResult {
    let house = House::start().await?;
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.device.is("obstruct", 7);
    house.device.is("obstruct_valid", 1);
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("cannot tell"), "{said}");
    assert_eq!(house.device.orders(), [""; 0]);
    house.stop().await
}

/// Opening is never refused because of the way.
#[tokio::test]
async fn an_open_order_goes_out_when_the_way_is_not_known() -> TestResult {
    let house = House::start().await?;
    house.device.is("obstruct", 1);
    house.device.is("obstruct_valid", 0);
    house.wants("cover.open_cover").await?;
    assert_eq!(house.device.orders(), [OPEN]);
    house.stop().await
}

/// No obstruct at all, and somebody opens the door: the order goes out.
#[tokio::test]
async fn no_obstruct_at_all_still_opens_the_door() -> TestResult {
    let house = House::start().await?;
    house.wants("cover.open_cover").await?;
    assert_eq!(house.device.orders(), [OPEN]);
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.stop().await
}

/// When the value counts again, the door closes.
#[tokio::test]
async fn the_door_closes_when_the_value_counts_again() -> TestResult {
    let house = House::start().await?;
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.device.is("obstruct", 0);
    house.device.is("obstruct_valid", 0);
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("cannot tell"), "{said}");
    assert_eq!(house.device.orders(), [""; 0]);
    house.device.is("obstruct_valid", 1);
    house.wants("cover.close_cover").await?;
    assert_eq!(house.device.orders(), [CLOSE]);
    house.device.is("door", 0);
    house.until_state(ID, "closed").await?;
    house.stop().await
}

/// No obstruct at all: no order to close goes out, and the sentence says why.
#[tokio::test]
async fn a_device_without_an_obstruct_sensor_closes_as_today() -> TestResult {
    let house = House::start().await?;
    house.device.forgets("obstruct");
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("cannot tell"), "{said}");
    assert!(said.contains("close it at the door itself"), "{said}");
    assert!(!said.contains("in the way"), "{said}");
    assert_eq!(house.device.orders(), [""; 0]);
    house.stop().await
}

/// Obstruct 0 once, and then missing: no order to close goes out.
#[tokio::test]
async fn obstruct_clear_once_and_then_missing_is_no_order_to_close() -> TestResult {
    let house = House::start().await?;
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    // It says once that the way is clear.
    house.device.is("obstruct", 0);
    house.device.is("dist", 42);
    house
        .until_state("sensor.garage_door_distance", "42")
        .await?;
    // And then it says nothing of the way any more.
    house.device.forgets("obstruct");
    house.device.is("dist", 43);
    house
        .until_state("sensor.garage_door_distance", "43")
        .await?;
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("cannot tell"), "{said}");
    assert!(said.contains("close it at the door itself"), "{said}");
    assert_eq!(house.device.orders(), [""; 0]);
    house.stop().await
}

/// After a second start, in which obstruct was never said, no order to close
/// goes out either: a new start knows nothing of the way.
#[tokio::test]
async fn a_second_start_in_which_obstruct_was_never_said_closes_nothing() -> TestResult {
    let device = OpenGarage::start().await?;
    // The first start sees that the way is clear.
    device.is("obstruct", 0);
    device.is("dist", 42);
    let folder = Scratch::new()?;
    {
        let home = home_in(&folder)?;
        let garage = Garage::start(&config(&device)?, &home)?;
        until(&home, "it is connected", || {
            garage.status() == GarageStatus::Connected
        })
        .await?;
        until(&home, "it has seen the clear way", || {
            state(&home, "sensor.garage_door_distance") == "42"
        })
        .await?;
        within(garage.stop()).await?;
        within(home.stop()).await??;
    }
    // The second start, in the same folder, is never told of the way.
    device.forgets("obstruct");
    let home = home_in(&folder)?;
    let garage = Garage::start(&config(&device)?, &home)?;
    until(&home, "it is connected again", || {
        garage.status() == GarageStatus::Connected
    })
    .await?;
    device.is("door", 1);
    until(&home, "the door is open", || state(&home, ID) == "open").await?;
    let said = refused(&home, "cover.close_cover", ID).await?;
    assert!(said.contains("cannot tell"), "{said}");
    assert!(said.contains("close it at the door itself"), "{said}");
    assert_eq!(device.orders(), [""; 0]);
    within(garage.stop()).await?;
    within(home.stop()).await??;
    Ok(())
}

/// Obstruct 0 and the door open: the order to close goes out, as today.
#[tokio::test]
async fn a_clear_way_and_an_open_door_close_as_today() -> TestResult {
    let house = House::start().await?;
    house.device.is("obstruct", 0);
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.wants("cover.close_cover").await?;
    assert_eq!(house.device.orders(), [CLOSE]);
    house.device.is("door", 0);
    house.until_state(ID, "closed").await?;
    house.stop().await
}

/// Without `obstruct_valid` the value counts, as it does today: 1 is blocked,
/// and 0 is clear.
#[tokio::test]
async fn obstruct_without_obstruct_valid_counts_as_today() -> TestResult {
    let house = House::start().await?;
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.device.forgets("obstruct_valid");
    house.device.is("obstruct", 1);
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("in the way"), "{said}");
    assert_eq!(house.device.orders(), [""; 0]);
    house.device.is("obstruct", 0);
    house.wants("cover.close_cover").await?;
    assert_eq!(house.device.orders(), [CLOSE]);
    house.device.is("door", 0);
    house.until_state(ID, "closed").await?;
    house.stop().await
}

/// Somebody drives through while the door goes up.
#[tokio::test]
async fn a_car_below_a_door_that_opens_is_no_problem() -> TestResult {
    let house = House::start().await?;
    house.wants("cover.open_cover").await?;
    house.until_state(ID, "opening").await?;
    house.device.is("obstruct", 1);
    house.device.is("dist", 99);
    house
        .until_state("sensor.garage_door_distance", "99")
        .await?;
    assert_eq!(state(&house.home, ID), "opening");
    assert_eq!(state(&house.home, PROBLEM), "off");
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.stop().await
}

#[tokio::test]
async fn a_door_that_is_only_slow_has_no_problem_in_the_end() -> TestResult {
    let house = House::set_up(|config| {
        config.pace.travel = Duration::from_millis(100);
    })
    .await?;
    house.device.is("obstruct", 0);
    house.device.is("door", 1);
    house.until_state(ID, "open").await?;
    house.wants("cover.close_cover").await?;
    house.until_state(PROBLEM, "on").await?;
    house.device.is("door", 0);
    house.until_state(PROBLEM, "off").await?;
    assert_eq!(house.device.orders(), [CLOSE]);
    house.stop().await
}

/// The device has heard the order, and nobody has heard the answer. A second
/// one would stop the door, or turn it round.
#[tokio::test]
async fn a_second_press_after_a_lost_answer_moves_nothing() -> TestResult {
    let house = House::set_up(|config| {
        config.pace.answer = Duration::from_millis(300);
    })
    .await?;
    house.device.is_slow(Duration::from_secs(3600));
    refused(&house.home, "cover.open_cover", ID).await?;
    house.until_state(ID, "opening").await?;
    house.wants("cover.open_cover").await?;
    let said = refused(&house.home, "cover.close_cover", ID).await?;
    assert!(said.contains("moves at the moment"), "{said}");
    assert_eq!(house.device.orders(), [OPEN]);
    house.stop().await
}

/// The same when whoever has asked does not wait for the answer.
#[tokio::test]
async fn a_second_press_of_somebody_impatient_moves_nothing() -> TestResult {
    let house = House::start().await?;
    house.device.is_slow(Duration::from_secs(3600));
    let home = house.home.clone();
    let first = tokio::spawn(async move { call(&home, "cover.open_cover", ID, Value::Null).await });
    until(&house.home, "the order is there", || {
        house.device.orders().len() == 1
    })
    .await?;
    first.abort();
    let _ = first.await;
    house.until_state(ID, "opening").await?;
    house.wants("cover.open_cover").await?;
    assert_eq!(house.device.orders(), [OPEN]);
    house.stop().await
}

/// A device that says no has not moved anything, and can be asked again.
#[tokio::test]
async fn an_order_that_is_refused_is_not_under_way() -> TestResult {
    let house = House::start().await?;
    house.device.answers(48);
    refused(&house.home, "cover.open_cover", ID).await?;
    house.device.answers(1);
    house.wants("cover.open_cover").await?;
    assert_eq!(house.device.orders(), [OPEN, OPEN]);
    house.stop().await
}

#[tokio::test]
async fn what_the_device_says_no_with_is_a_sentence() -> TestResult {
    let house = House::start().await?;
    for (number, expected) in [
        (2, "does not take the key"),
        (16, "update its software"),
        (48, "cannot move the door"),
        (77, "number 77"),
    ] {
        house.device.answers(number);
        let said = refused(&house.home, "cover.open_cover", ID).await?;
        assert!(said.contains(expected), "{said}");
        assert!(!said.contains("example"), "{said}");
    }
    // While the question is out, the door is on its way for a moment.
    house.until_state(ID, "closed").await?;
    house.stop().await
}

/// The door may move already, so nobody gives the order again.
#[tokio::test]
async fn an_order_without_an_answer_is_given_once() -> TestResult {
    let house = House::set_up(|config| {
        config.pace.answer = Duration::from_millis(300);
    })
    .await?;
    house.device.is_slow(Duration::from_secs(3600));
    let said = refused(&house.home, "cover.open_cover", ID).await?;
    assert!(said.contains("look at the door"), "{said}");
    assert!(!said.contains("example"), "{said}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(house.device.orders(), [OPEN]);
    house.stop().await
}

#[tokio::test]
async fn a_device_that_comes_back_is_found_again() -> TestResult {
    let mut house = House::start().await?;
    house.device.goes_away().await;
    house.until_it_is(GarageStatus::Away).await?;
    house.until_state(ID, "unavailable").await?;
    house.device.is("door", 1);
    house.device.comes_back().await?;
    house.until_state(ID, "open").await?;
    house.stop().await
}

#[tokio::test]
async fn something_else_at_the_address_is_no_door() -> TestResult {
    let house = House::start().await?;
    let long = "x".repeat(100 * 1024);
    for odd in ["<html>", "{}", "[1]", "{\"door\":", &long] {
        house.device.says(Some(odd));
        house.until_it_is(GarageStatus::OtherDevice).await?;
        house.until_state(ID, "unavailable").await?;
        house.device.says(None);
        house.until_it_is(GarageStatus::Connected).await?;
    }
    // The one of the neighbours.
    house.device.is("mac", "00:00:5E:00:53:02");
    house.until_it_is(GarageStatus::OtherDevice).await?;
    house.until_state(ID, "unavailable").await?;
    house.stop().await
}

#[tokio::test]
async fn nobody_reads_the_key_in_the_settings() -> TestResult {
    let device = OpenGarage::start().await?;
    assert!(!format!("{:?}", config(&device)?).contains("example"));
    let folder = Scratch::new()?;
    let home = home_in(&folder)?;
    let odd = GarageConfig {
        host: "example.com/x?".to_owned(),
        ..config(&device)?
    };
    assert!(Garage::start(&odd, &home).is_err());
    within(home.stop()).await??;
    Ok(())
}
