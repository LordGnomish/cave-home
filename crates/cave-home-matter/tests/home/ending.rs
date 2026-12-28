// SPDX-License-Identifier: Apache-2.0
//! The end, in any order.

use crate::TestResult;
use crate::device::{DIGITS, Device, Memory, NO_ANSWER, at};
use crate::support::{Folder, House, until};
use cave_home_matter::home::{Matter, MatterConfig, Removed};
use cave_home_matter::store::FILE_NAME;
use cave_home_matter::tlv::Value;
use std::time::{Duration, Instant};

const LAMP: &str = "light.example_lamp";

#[tokio::test]
async fn a_stop_leaves_the_devices_in_the_home() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let home = house.home.clone();
    let begin = Instant::now();
    house.matter.stop().await;
    assert!(begin.elapsed() < Duration::from_secs(5));
    assert!(home.states().is_state(LAMP, "unavailable"));
    // The lamp was told, and does not call for somebody who is not there.
    until(|| !lamp.is_watched()).await?;
    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    assert!(home.states().is_state(LAMP, "unavailable"));
    home.stop().await?;
    Ok(())
}

#[tokio::test]
async fn the_home_can_end_first() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    house.home.stop().await?;
    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    tokio::time::timeout(Duration::from_secs(10), house.matter.stop()).await?;
    Ok(())
}

#[tokio::test]
async fn one_that_is_dropped_ends_as_well() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let House { home, matter, .. } = house;
    drop(matter);
    until(|| home.states().is_state(LAMP, "unavailable")).await?;
    until(|| !lamp.is_watched()).await?;
    home.stop().await?;
    Ok(())
}

/// Somebody stops the hub while a device is being looked for.
#[tokio::test]
async fn a_stop_does_not_wait_for_a_device_that_is_not_there() -> TestResult {
    let house = House::new().await?;
    let missing = house.matter.add(DIGITS);
    let cut = tokio::time::timeout(Duration::from_millis(100), missing).await;
    assert!(cut.is_err());
    let begin = Instant::now();
    house.stop().await?;
    assert!(begin.elapsed() < Duration::from_secs(5));
    Ok(())
}

/// The system does not wait for long when the hub is to stop. A lamp that is
/// being removed says nothing any more, and neither does one that is being added.
#[tokio::test]
async fn a_stop_ends_in_time_whatever_is_going_on() -> TestResult {
    let (house, silent) = House::with(Memory::lamp()?).await?;
    silent.refuse(0x3E, 0x0A, NO_ANSWER);
    let new = Device::start(Memory::lamp()?, &house.network).await?;
    new.refuse(0x3E, 0x04, NO_ANSWER);
    let both = async { tokio::join!(house.matter.remove(LAMP), house.matter.add(DIGITS)) };
    let cut = tokio::time::timeout(Duration::from_secs(1), both).await;
    assert!(cut.is_err());
    let begin = Instant::now();
    let house = house.restart().await?;
    assert!(begin.elapsed() < Duration::from_secs(9));
    // What somebody has removed is gone, and what is not added is not there.
    assert_eq!(house.matter.devices().await, []);
    assert_eq!(house.entities(), Vec::<String>::new());
    Ok(())
}

/// A person who asks which devices there are wants to know which are away.
#[tokio::test]
async fn a_device_that_is_away_is_told_from_the_others() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let is_there = |devices: &[cave_home_matter::home::Device]| {
        let all = devices.iter().map(|one| one.is_there);
        all.collect::<Vec<_>>()
    };
    assert_eq!(is_there(&house.matter.devices().await), [true]);
    let (folder, network) = house.stop().await?;
    drop(lamp.stop().await?);
    let house = House::again(folder, network).await?;
    let devices = house.matter.devices().await;
    assert_eq!(is_there(&devices), [false]);
    assert_eq!(devices[0].entities, [LAMP]);
    Ok(())
}

#[tokio::test]
async fn nothing_starts_with_a_damaged_key() -> TestResult {
    let folder = Folder::new()?;
    std::fs::write(folder.path().join(FILE_NAME), b"broken")?;
    let home = cave_home_hub::Home::start(cave_home_hub::HomeConfig {
        data_dir: folder.path().to_owned(),
    })?;
    let started = Matter::start(MatterConfig::new(folder.path()), home.clone()).await;
    let error = started.err().ok_or("it has started")?.to_string();
    assert!(error.contains(FILE_NAME), "{error}");
    home.stop().await?;
    Ok(())
}

#[tokio::test]
async fn two_devices_can_be_added_at_the_same_time() -> TestResult {
    let house = House::new().await?;
    let one = Device::start(Memory::lamp()?, &house.network).await?;
    let (first, second) = tokio::join!(house.matter.add(DIGITS), house.matter.add(DIGITS));
    // There is one device with these digits: one of the two gets it.
    assert!(first.is_ok() != second.is_ok(), "{first:?} {second:?}");
    assert!(one.is_member());
    let other = Device::start(Memory::lamp()?, &house.network).await?;
    house.matter.add(DIGITS).await?;
    assert!(other.is_member());
    assert_eq!(house.entities(), [LAMP, "light.example_lamp_2"]);
    Ok(())
}

/// The key is lost, and the home still knows what it had: nobody can reach
/// that any more, and it can be removed, so that a new device has its name.
#[tokio::test]
async fn what_is_left_of_an_earlier_key_can_be_removed() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let warm = [(0x402, 0, Value::Signed(2100))];
    let mut other = Memory::new(0xFFF1, 0x8000)?.with(1, &[0x0302], warm);
    other.discriminator = 0x200;
    let _other = Device::start(other, &house.network).await?;
    house.matter.add("03331712331").await?;
    assert_eq!(house.matter.left_over(), Vec::<String>::new());
    let (folder, network) = house.stop().await?;
    std::fs::remove_file(folder.path().join(FILE_NAME))?;
    let house = House::again(folder, network).await?;
    // Also after one more start.
    let house = house.restart().await?;
    let id = "light.example_lamp";
    let sensor = "sensor.example_lamp_temperature";
    assert_eq!(house.matter.left_over(), [id, sensor]);
    assert_eq!(house.state(id).as_deref(), Some("unavailable"));
    assert_eq!(house.matter.devices().await, []);
    assert_eq!(house.matter.forget_left_over("light.other"), None);
    assert_eq!(house.matter.left_over_with(id), Some(vec![id.to_owned()]));
    let gone = house.matter.forget_left_over(id);
    assert_eq!(gone, Some(vec![id.to_owned()]));
    // The other device can still come back with a copy of the key.
    assert_eq!(house.matter.left_over(), [sensor]);
    // It has been reset, and is called as before.
    drop(lamp.stop().await?);
    let _lamp = Device::start(Memory::lamp()?, &house.network).await?;
    assert_eq!(house.matter.add(DIGITS).await?.entities, [id]);
    // What the home has now is not left over.
    assert_eq!(house.matter.forget_left_over(id), None);
    house.is(id, "off").await
}

/// Somebody removes a lamp that is away, which takes a moment, and somebody
/// else looks at the same time. The lamp has the key of the home.
#[tokio::test]
async fn what_is_being_removed_is_not_left_over() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?.talkative()).await?;
    drop(lamp.stop().await?);
    house.is(LAMP, "unavailable").await?;
    let look = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(house.entities(), [LAMP]);
        assert_eq!(house.matter.left_over(), Vec::<String>::new());
        assert_eq!(house.matter.forget_left_over(LAMP), None);
    };
    let (removed, ()) = tokio::join!(house.matter.remove(LAMP), look);
    assert_eq!(removed?, Removed::OnlyHere);
    assert_eq!(house.entities(), Vec::<String>::new());
    assert_eq!(house.matter.left_over(), Vec::<String>::new());
    Ok(())
}
