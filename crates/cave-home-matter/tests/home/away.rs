// SPDX-License-Identifier: Apache-2.0
//! Devices that go, come back, and are called something else.

use crate::TestResult;
use crate::device::{Device, Memory, at};
use crate::support::{House, until};
use cave_home_matter::store::{FILE_NAME, Store};
use cave_home_matter::tlv::Value;
use serde_json::json;
use std::time::Duration;

const LAMP: &str = "light.example_lamp";

#[tokio::test]
async fn a_lamp_without_power_is_not_available_and_comes_back() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?.talkative()).await?;
    let mut memory = lamp.stop().await?;
    house.is(LAMP, "unavailable").await?;
    // Somebody has switched it meanwhile. It is somewhere else now, because
    // the test cannot have the same port again.
    memory.attributes.insert(at(1, 6, 0), Value::Bool(true));
    let lamp = Device::start(memory, &house.network).await?;
    house.is(LAMP, "on").await?;
    // The two have gone on from their last session.
    assert_eq!(lamp.sessions(), (0, 1));
    house
        .call("light.turn_off", json!({"entity_id": LAMP}))
        .await?;
    house.is(LAMP, "off").await?;
    Ok(())
}

/// A lamp that is quiet for a while is still there: it says so.
#[tokio::test]
async fn a_quiet_lamp_stays_available() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?.talkative()).await?;
    let end = tokio::time::Instant::now() + Duration::from_millis(3500);
    while tokio::time::Instant::now() < end {
        assert_eq!(house.state(LAMP).as_deref(), Some("off"));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(lamp.sessions(), (1, 0));
    Ok(())
}

/// The power was away for a moment, and nobody has noticed until somebody
/// wants something of the lamp. He gets it.
#[tokio::test]
async fn a_command_reaches_a_lamp_that_has_started_again() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let lamp = Device::start(lamp.stop().await?, &house.network).await?;
    house
        .call("light.turn_on", json!({"entity_id": LAMP}))
        .await?;
    house.is(LAMP, "on").await?;
    assert_eq!(lamp.get(at(1, 6, 0)), Some(Value::Bool(true)));
    Ok(())
}

#[tokio::test]
async fn a_lamp_that_has_forgotten_the_session_makes_a_new_one() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?.talkative()).await?;
    lamp.forget_sessions();
    until(|| lamp.is_watched()).await?;
    assert_eq!(lamp.sessions(), (2, 0));
    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    house.is(LAMP, "on").await?;
    Ok(())
}

#[tokio::test]
async fn the_home_is_the_same_after_a_restart_of_the_hub() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    house.is(LAMP, "on").await?;
    house.home.entities().rename(LAMP, Some("Reading lamp"))?;
    let house = house.restart().await?;
    house.is(LAMP, "on").await?;
    assert_eq!(
        house.attribute(LAMP, "friendly_name"),
        json!("Reading lamp")
    );
    assert_eq!(house.entities(), [LAMP]);
    // Without showing certificates once more.
    assert_eq!(lamp.sessions(), (1, 1));
    house
        .call("light.turn_off", json!({"entity_id": LAMP}))
        .await?;
    house.is(LAMP, "off").await?;
    Ok(())
}

/// The hub starts while the lamp has no power: it knows the lamp, and waits.
#[tokio::test]
async fn a_lamp_that_is_away_when_the_hub_starts_comes_later() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let memory = lamp.stop().await?;
    let house = house.restart().await?;
    assert_eq!(house.state(LAMP).as_deref(), Some("unavailable"));
    let _lamp = Device::start(memory, &house.network).await?;
    house.is(LAMP, "off").await?;
    Ok(())
}

/// It would take a minute and more to find out that nobody is at the old
/// address any more, and there is no need to.
#[tokio::test]
async fn a_lamp_at_another_address_is_followed_at_once() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?.patient()).await?;
    house.is(LAMP, "off").await?;
    let lamp = Device::start(lamp.stop().await?, &house.network).await?;
    until(|| lamp.is_watched()).await?;
    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    house.is(LAMP, "on").await
}

/// The lamp says that it is there and does not answer. The hub does not wait
/// for it when it has to stop.
#[tokio::test]
async fn a_silent_lamp_does_not_keep_the_hub_from_stopping() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?.patient()).await?;
    let all = house.network.changes().borrow().clone();
    let (key, mut lamp_there) = all.into_iter().next().ok_or("nobody is there")?;
    lamp.stop().await?;
    lamp_there.text.insert("T".to_owned(), "0".to_owned());
    house.network.announce(key.0, lamp_there);
    tokio::time::sleep(Duration::from_millis(200)).await;
    tokio::time::timeout(Duration::from_secs(10), house.stop()).await??;
    Ok(())
}

/// Nobody announces the lamp any more, but it is where it was.
#[tokio::test]
async fn the_last_address_is_enough() -> TestResult {
    let (house, _lamp) = House::with(Memory::lamp()?).await?;
    let folder = house.home.file_path().parent().ok_or("no folder")?;
    let store = Store::open(folder)?;
    let node = store.devices().first().ok_or("no device")?.node;
    let instance = store.authority().instance(node)?;
    let network = house.network.clone();
    network.is_gone(cave_home_matter::discovery::Kind::Member, &instance);
    let house = house.restart().await?;
    house.is(LAMP, "off").await?;
    Ok(())
}

/// Somebody gives the lamp a name in the app of another maker.
#[tokio::test]
async fn a_new_name_is_shown_and_the_id_stays() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    lamp.set(at(0, 0x28, 5), Value::from("Desk\u{0} \nlamp "))
        .await;
    house
        .until(|house| house.attribute(LAMP, "friendly_name") == json!("Desk lamp"))
        .await?;
    assert_eq!(house.entities(), [LAMP]);
    Ok(())
}

#[tokio::test]
async fn a_press_from_before_switches_nothing_now() -> TestResult {
    let button = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x000F],
        [
            (0x3B, 0, Value::from(2_u8)),
            (0x3B, 1, Value::from(0_u8)),
            (0x3B, 0xFFFC, Value::from(2_u32)),
        ],
    );
    let (house, device) = House::with(button).await?;
    let id = "event.example_lamp_button";
    let (folder, network) = house.stop().await?;
    // The hub is not there when the button is pressed.
    let pressed = || Value::structure([(0, Some(Value::from(1_u8)))]);
    device.happens(1, 0x3B, 1, pressed()).await;
    let house = House::again(folder, network).await?;
    house.is(id, "unknown").await?;
    device.happens(1, 0x3B, 1, pressed()).await;
    house
        .until(|house| house.attribute(id, "event_type") == json!("initial_press"))
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_device_that_is_removed_is_gone_everywhere() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let removed = house.matter.remove(LAMP).await?;
    assert_eq!(removed, cave_home_matter::home::Removed::Everywhere);
    assert_eq!(house.entities(), Vec::<String>::new());
    assert!(house.home.devices().list().is_empty());
    assert!(!lamp.is_member());
    assert!(house.matter.remove(LAMP).await.is_err());
    let house = house.restart().await?;
    assert_eq!(house.entities(), Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn a_device_that_is_lost_can_be_removed_as_well() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?.talkative()).await?;
    drop(lamp.stop().await?);
    house.is(LAMP, "unavailable").await?;
    let removed = house.matter.remove(LAMP).await?;
    assert_eq!(removed, cave_home_matter::home::Removed::OnlyHere);
    assert_eq!(house.entities(), Vec::<String>::new());
    let (folder, _) = house.stop().await?;
    let file = std::fs::read_to_string(folder.path().join(FILE_NAME))?;
    assert!(file.contains("\"devices\": []"), "{file}");
    Ok(())
}
