// SPDX-License-Identifier: Apache-2.0
//! What the home shows of a lock that is connected to it.

use crate::lock::{ID, Lock, but, front_door};
use crate::support::{Events, FRONT_DOOR, Hub, Scratch, TestResult, error};
use cave_home_lock::Lang;
use cave_home_lock::home::{MAX_DEVICES, NukiConfig};
use cave_home_mqtt::packet::QoS;
use serde_json::json;

const DOOR: &str = "binary_sensor.front_door";

#[tokio::test]
async fn a_lock_is_in_the_home_with_everything_it_says() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    let expected = [
        ("binary_sensor.front_door", "off"),
        ("binary_sensor.front_door_battery", "off"),
        ("binary_sensor.front_door_battery_charging", "off"),
        ("binary_sensor.front_door_door_sensor_battery", "off"),
        (FRONT_DOOR, "locked"),
        ("sensor.front_door_battery", "74"),
    ];
    let mut shown = hub.shown();
    shown.sort();
    assert_eq!(
        shown,
        expected.map(|(id, state)| (id.to_owned(), state.to_owned()))
    );
    assert_eq!(
        hub.attributes(FRONT_DOOR),
        json!({ "supported_features": 1 })
    );
    assert_eq!(hub.attributes(DOOR), json!({ "device_class": "door" }));
    assert_eq!(
        hub.attributes("sensor.front_door_battery"),
        json!({ "device_class": "battery", "state_class": "measurement", "unit_of_measurement": "%" })
    );

    let devices = hub.home.devices().list();
    let [device] = &devices[..] else {
        return Err(format!("one device: {devices:?}").into());
    };
    assert_eq!(device.name.as_deref(), Some("Front door"));
    assert_eq!(device.sw_version.as_deref(), Some("4.9.3"));
    assert_eq!(device.serial_number.as_deref(), Some(ID));
    assert_eq!(
        device.manufacturer.as_deref(),
        Some("Nuki Home Solutions GmbH")
    );
    assert_eq!(
        device.model.as_deref(),
        Some("Smart Lock (3rd or 4th generation)")
    );
    assert!(
        device
            .identifiers
            .contains(&("nuki".to_owned(), ID.to_owned()))
    );

    lock.says("doorsensorState", "3").await?;
    hub.until_it_is(DOOR, "on").await?;
    lock.says("batteryChargeState", "9").await?;
    lock.says("batteryCritical", "true").await?;
    hub.until_it_is("binary_sensor.front_door_battery", "on")
        .await?;
    assert_eq!(hub.state("sensor.front_door_battery").as_deref(), Some("9"));
    lock.says("batteryCharging", "true").await?;
    hub.until_it_is("binary_sensor.front_door_battery_charging", "on")
        .await?;
    lock.says("keypadBatteryCritical", "true").await?;
    hub.until_it_is("binary_sensor.front_door_keypad_battery", "on")
        .await?;
    lock.says("keypadBatteryCritical", "false").await?;
    hub.until_it_is("binary_sensor.front_door_keypad_battery", "off")
        .await?;
    hub.stop().await
}

#[tokio::test]
async fn every_state_of_the_lock_is_shown_as_it_is() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    for (code, state) in [
        ("2", "unlocking"),
        ("3", "unlocked"),
        ("7", "opening"),
        ("5", "open"),
        ("6", "unlocked"),
        ("4", "locking"),
        ("254", "jammed"),
        ("1", "locked"),
        // It says that it does not know, or something nobody understands.
        ("0", "unknown"),
        ("1", "locked"),
        ("255", "unknown"),
        ("1", "locked"),
        ("locked", "unknown"),
    ] {
        lock.says("state", code).await?;
        hub.until_it_is(FRONT_DOOR, state).await?;
    }
    hub.stop().await
}

#[tokio::test]
async fn a_lock_that_is_cut_off_is_not_locked() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    Lock::at(&hub).await?.loses_connection();
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    for (id, state) in hub.shown() {
        assert_eq!(state, "unavailable", "{id}");
    }
    let mut changes = Events::of(&hub.home, "state_changed");

    // It is back, and has not said how it is.
    let mut lock = Lock::arrive(&hub, ID, true).await?;
    lock.says("connected", "true").await?;
    hub.until_it_is(FRONT_DOOR, "unknown").await?;
    lock.says("state", "3").await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    let states = changes.states_of(FRONT_DOOR);
    assert_eq!(states, ["unknown", "unlocked"]);
    hub.stop().await
}

/// The broker keeps the last words of a lock on disk, and the hub was off.
#[tokio::test]
async fn what_was_kept_from_before_a_restart_is_not_how_it_is_now() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::before(&scratch).await?;
    for (name, value) in front_door() {
        hub.says(&format!("nuki/{ID}/{name}"), &value, true).await?;
    }
    hub.says(&format!("nuki/{ID}/connected"), "false", true)
        .await?;
    let mut changes = Events::of(&hub.home, "state_changed");
    hub.listen(NukiConfig::default()).await?;
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;

    let mut lock = Lock::arrive(&hub, ID, true).await?;
    lock.says("connected", "true").await?;
    hub.until_it_is(FRONT_DOOR, "unknown").await?;
    lock.introduce(&but(
        front_door(),
        &[("state", "254"), ("doorsensorState", "3")],
    ))
    .await?;
    hub.until_it_is(FRONT_DOOR, "jammed").await?;
    hub.until_it_is(DOOR, "on").await?;
    let states = changes.states_of(FRONT_DOOR);
    assert!(!states.contains(&"locked".to_owned()), "{states:?}");
    hub.stop().await
}

/// Only the adapter starts again. The lock was there all the time.
#[tokio::test]
async fn what_was_kept_of_a_lock_that_is_there_counts() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    hub.stop_listening().await?;
    hub.until_it_is(FRONT_DOOR, "unavailable").await?;
    // Nobody listens to this one.
    lock.says("state", "3").await?;
    lock.tells("lockActionEvent", "1,0,40001,0,0").await?;
    hub.listen(NukiConfig::default()).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    assert_eq!(hub.has("changed_by"), json!(null));
    let keypad = hub.state("binary_sensor.front_door_keypad_battery");
    assert_eq!(keypad, None, "it has none");
    hub.stop().await
}

#[tokio::test]
async fn whoever_moves_the_bolt_is_named() -> TestResult {
    let scratch = Scratch::new()?;
    let config = NukiConfig {
        people: [(40_001, "Ada".to_owned())].into(),
        ..NukiConfig::default()
    };
    let hub = Hub::with(&scratch, config).await?;
    let mut lock = Lock::at(&hub).await?;
    for (event, states, state, name, by) in [
        (
            "1,0,40001,7001,1",
            &[2, 3][..],
            "unlocked",
            json!("Ada"),
            json!("keypad"),
        ),
        (
            "2,2,0,0,1",
            &[4, 1],
            "locked",
            json!("Button at the lock"),
            json!("button"),
        ),
        (
            "3,3,40002,0,3",
            &[7, 5],
            "open",
            json!("Remote control"),
            json!("fob"),
        ),
        (
            "2,6,0,0,0",
            &[4, 1],
            "locked",
            json!("The lock itself"),
            json!("auto_lock"),
        ),
        (
            "1,0,40002,0,0",
            &[2, 3],
            "unlocked",
            json!("Nuki app"),
            json!("app"),
        ),
        (
            "2,172,0,0,0",
            &[4, 1],
            "locked",
            json!("Another program in your home"),
            json!("program"),
        ),
    ] {
        // Twice, as a message can come.
        lock.tells("lockActionEvent", event).await?;
        lock.tells("lockActionEvent", event).await?;
        lock.moves(states).await?;
        hub.until_it_is(FRONT_DOOR, state).await?;
        assert_eq!(
            (hub.has("changed_by"), hub.has("last_action_by")),
            (name, by),
            "{event}"
        );
    }
    // Somebody comes with a key, and the lock says nothing about that.
    lock.moves(&[3]).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    assert_eq!(
        hub.attributes(FRONT_DOOR),
        json!({ "supported_features": 1 })
    );
    hub.stop().await
}

#[tokio::test]
async fn names_are_in_the_language_of_the_home() -> TestResult {
    let scratch = Scratch::new()?;
    let config = NukiConfig {
        language: Lang::Tr,
        ..NukiConfig::default()
    };
    let hub = Hub::with(&scratch, config).await?;
    let _lock = Lock::connect(&hub, &but(front_door(), &[("name", "Kapı")])).await?;
    hub.until_it_is("lock.kapi", "locked").await?;
    let battery = hub
        .home
        .states()
        .get("sensor.kapi_pil")
        .ok_or("no battery")?;
    assert_eq!(battery.attributes["friendly_name"], "Kapı Pil");
    hub.stop().await
}

/// The household gives it another name, and takes the sensor off the door.
#[tokio::test]
async fn a_lock_that_changes_keeps_its_place() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    lock.says("name", "Street").await?;
    lock.says("doorsensorState", "240").await?;
    hub.until_it_is(DOOR, "unknown").await?;
    let state = hub.home.states().get(FRONT_DOOR).ok_or("no lock")?;
    assert_eq!(state.attributes["friendly_name"], "Street");
    assert_eq!(state.state, "locked");
    lock.says("doorsensorState", "1").await?;
    hub.until_it_is(DOOR, "unavailable").await?;
    lock.says("doorsensorState", "2").await?;
    hub.until_it_is(DOOR, "off").await?;
    hub.stop().await
}

#[tokio::test]
async fn a_home_has_room_for_so_many_locks() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    for number in 1..=MAX_DEVICES + 3 {
        for (name, value) in [("connected", "true"), ("deviceType", "4"), ("state", "1")] {
            hub.says(&format!("nuki/{number:X}/{name}"), value, false)
                .await?;
        }
    }
    let count = |hub: &Hub| hub.home.devices().list().len();
    hub.until("every place is taken", |hub| count(hub) == MAX_DEVICES)
        .await?;
    hub.says("nuki/1/state", "3", false).await?;
    hub.until_it_is("lock.nuki_1", "unlocked").await?;
    assert_eq!(count(&hub), MAX_DEVICES);
    assert_eq!(hub.state("lock.nuki_21"), None);
    hub.stop().await
}

#[tokio::test]
async fn a_stop_leaves_the_locks_unavailable() -> TestResult {
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let _lock = Lock::at(&hub).await?;
    hub.stop_listening().await?;
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unavailable"));
    let gone = hub.call("nuki.lock_n_go", FRONT_DOOR, json!({})).await;
    assert!(
        error(gone).contains("lock_n_go"),
        "the service has gone as well"
    );
    hub.stop().await
}

/// Somebody says so much at once that the word of the lock gets lost.
#[tokio::test]
async fn what_was_lost_is_fetched_once_more() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::forgetful(&scratch, 8 * 1024).await?;
    let event = format!("nuki/{ID}/lockActionEvent");
    hub.says(&event, "1,0,40001,0,0", true).await?;
    let mut lock = Lock::at(&hub).await?;
    let mut changes = Events::of(&hub.home, "state_changed");
    let noise = hub.neighbour().await?;
    let publisher = noise.publisher();
    let state = format!("nuki/{ID}/state");
    publisher
        .publish_retained(&state, "3", QoS::AtMostOnce)
        .await?;
    for number in 0x100..0x400 {
        let topic = format!("nuki/{number:X}/state");
        publisher.publish(&topic, "1", QoS::AtMostOnce).await?;
    }
    drop(noise);
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    // The broker has an action as well, and nobody knows from when.
    lock.says("batteryChargeState", "73").await?;
    hub.until_it_is("sensor.front_door_battery", "73").await?;
    assert_eq!(hub.has("changed_by"), json!(null));
    lock.says("state", "1").await?;
    hub.until_it_is(FRONT_DOOR, "locked").await?;
    let states = changes.states_of(FRONT_DOOR);
    assert_eq!(states, ["unlocked", "locked"], "it was there all the time");
    hub.stop().await
}

/// Somebody takes the lock out of the home by hand. It is still at the door.
#[tokio::test]
async fn a_lock_that_was_removed_comes_back_when_it_moves() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    hub.home.remove_entity(FRONT_DOOR)?;
    lock.moves(&[3]).await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    hub.stop().await
}

/// Its battery was low once, so there is a keypad. The household has changed the
/// battery while the hub was off.
#[tokio::test]
async fn a_keypad_that_was_there_once_is_still_there() -> TestResult {
    const KEYPAD: &str = "binary_sensor.front_door_keypad_battery";
    let scratch = Scratch::new()?;
    let mut hub = Hub::start(&scratch).await?;
    let mut lock = Lock::at(&hub).await?;
    assert_eq!(hub.state(KEYPAD), None);
    lock.says("keypadBatteryCritical", "true").await?;
    hub.until_it_is(KEYPAD, "on").await?;
    hub.stop_listening().await?;
    lock.says("keypadBatteryCritical", "false").await?;
    hub.listen(NukiConfig::default()).await?;
    hub.until_it_is(KEYPAD, "off").await?;
    hub.stop().await
}

/// A lock that connects again says little more than that it is there, and the
/// broker of a hub that has started again knows nothing of it.
#[tokio::test]
async fn a_lock_that_only_says_that_it_is_there_is_known_from_before() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let lock = Lock::at(&hub).await?;
    hub.stop().await?;
    lock.loses_connection();

    let hub = Hub::start(&scratch).await?;
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unavailable"));
    let mut lock = Lock::connect(&hub, &Vec::new()).await?;
    hub.until_it_is(FRONT_DOOR, "unknown").await?;
    hub.until_it_is(DOOR, "unknown").await?;
    let devices = hub.home.devices().list();
    let [device] = &devices[..] else {
        return Err(format!("one device: {devices:?}").into());
    };
    assert_eq!(device.name.as_deref(), Some("Front door"));
    assert_eq!(device.sw_version.as_deref(), Some("4.9.3"));
    assert_eq!(
        device.model.as_deref(),
        Some("Smart Lock (3rd or 4th generation)")
    );
    lock.says("state", "3").await?;
    hub.until_it_is(FRONT_DOOR, "unlocked").await?;
    lock.says("doorsensorState", "3").await?;
    hub.until_it_is(DOOR, "on").await?;
    hub.stop().await
}

/// Somebody has changed the device behind the number, and it says so.
#[tokio::test]
async fn what_a_lock_says_about_itself_goes_before_what_is_remembered() -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    Lock::at(&hub).await?.loses_connection();
    hub.stop().await?;
    let hub = Hub::start(&scratch).await?;
    let strange = [("deviceType", "9".to_owned()), ("state", "1".to_owned())];
    let _lock = Lock::connect(&hub, &strange.to_vec()).await?;
    let _other = Lock::arrive(&hub, "77", true).await?;
    for (name, value) in [("connected", "true"), ("deviceType", "4"), ("state", "1")] {
        hub.says(&format!("nuki/77/{name}"), value, false).await?;
    }
    hub.until_it_is("lock.nuki_77", "locked").await?;
    assert_eq!(hub.state(FRONT_DOOR).as_deref(), Some("unavailable"));
    hub.stop().await
}
