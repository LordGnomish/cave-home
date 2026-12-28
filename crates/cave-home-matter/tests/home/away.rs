// SPDX-License-Identifier: Apache-2.0
//! Devices that go, come back, and are called something else.

use crate::TestResult;
use crate::device::{DIGITS, Device, Habit, Memory, NO_ANSWER, at};
use crate::relay::Relay;
use crate::support::{House, until};
use cave_home_hub::NewEntity;
use cave_home_matter::home::{RemoveError, Removed};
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
    device.says_it_again().await;
    assert_eq!(house.state(id).as_deref(), Some("unknown"));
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
    assert_eq!(removed, Removed::Everywhere);
    assert_eq!(house.entities(), Vec::<String>::new());
    assert_eq!(house.home.devices().list(), []);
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
    assert_eq!(removed, Removed::OnlyHere);
    assert_eq!(house.entities(), Vec::<String>::new());
    let (folder, _) = house.stop().await?;
    let file = std::fs::read_to_string(folder.path().join(FILE_NAME))?;
    assert!(file.contains("\"devices\": []"), "{file}");
    Ok(())
}

/// Somebody wants the lamp on, and does not wait for it: it does not go on
/// later, when it is there again and nobody expects that.
#[tokio::test]
async fn what_nobody_waits_for_any_more_is_not_done() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let memory = lamp.stop().await?;
    let lamp_only = || json!({"entity_id": LAMP});
    let briefly = Duration::from_millis(100);
    // The first one is on its way, and the second one waits behind it.
    let (one, other) = tokio::join!(
        tokio::time::timeout(briefly, house.call("light.turn_on", lamp_only())),
        tokio::time::timeout(briefly, house.call("light.turn_on", lamp_only())),
    );
    assert!(one.is_err() && other.is_err(), "{one:?} {other:?}");
    let lamp = Device::start(memory, &house.network).await?;
    until(|| lamp.is_watched()).await?;
    house.call("light.turn_off", lamp_only()).await?;
    let heard: Vec<_> = lamp.heard().iter().map(|(one, _)| one.command).collect();
    assert_eq!(heard, [0]);
    // One new session is enough for all of it.
    assert_eq!(lamp.sessions(), (0, 1));
    Ok(())
}

/// A device that says goodbye has started again when it is back, also at the
/// same address.
#[tokio::test]
async fn a_lamp_that_was_gone_gets_a_new_session() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let all = house.network.changes().borrow().clone();
    let ((kind, instance), there) = all.into_iter().next().ok_or("nobody is there")?;
    house.network.is_gone(kind, &instance);
    tokio::time::sleep(Duration::from_millis(200)).await;
    house.network.announce(kind, there);
    until(|| lamp.sessions() == (1, 1)).await?;
    Ok(())
}

/// One with a battery that sleeps has to wake up for everything it says.
#[tokio::test]
async fn a_device_that_sleeps_may_be_silent_for_longer() -> TestResult {
    let (_house, lamp) = House::with(Memory::lamp()?).await?;
    assert_eq!(lamp.may_be_silent(), 60);
    let (_house, asleep) = House::with(Memory::lamp()?.patient()).await?;
    assert_eq!(asleep.may_be_silent(), 600);
    Ok(())
}

#[tokio::test]
async fn what_nobody_has_asked_for_changes_nothing() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let said = lamp.say_unasked(at(1, 6, 0), Value::Bool(true)).await;
    assert!(said.is_err(), "it is told that nobody listens");
    assert_eq!(house.state(LAMP).as_deref(), Some("off"));
    // The rest goes on.
    lamp.set(at(1, 8, 0), Value::from(9_u8)).await;
    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    house.is(LAMP, "on").await?;
    assert_eq!(lamp.sessions(), (1, 0));
    Ok(())
}

/// The number of the home is in the ids of what others have as well.
#[tokio::test]
async fn only_what_is_from_matter_can_be_removed() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let own = house.home.entities().get(LAMP).ok_or("no lamp")?;
    let other = house.home.add_entity(
        NewEntity {
            platform: "example".to_owned(),
            unique_id: own.unique_id,
            domain: "light".to_owned(),
            name: "Other".to_owned(),
            device: None,
        },
        None,
    )?;
    let removed = house.matter.remove(&other).await;
    assert!(
        matches!(removed, Err(RemoveError::NotThere(_))),
        "{removed:?}"
    );
    assert!(lamp.is_member());
    Ok(())
}

/// Somebody has removed the lamp from the home, and something else has its id
/// now. What the lamp says is not about that.
#[tokio::test]
async fn a_lamp_does_not_speak_for_what_has_its_id_now() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    house.home.remove_entity(LAMP)?;
    let other = house.home.add(
        NewEntity {
            platform: "example".to_owned(),
            unique_id: "1".to_owned(),
            domain: "light".to_owned(),
            name: "Example Lamp".to_owned(),
            device: None,
        },
        None,
    )?;
    assert_eq!(other.id().as_deref(), Some(LAMP));
    lamp.set(at(1, 6, 0), Value::Bool(true)).await;
    lamp.set(at(1, 8, 0), Value::from(9_u8)).await;
    // The lamp is still a member, so it comes back, by another name.
    house.is("light.example_lamp_2", "on").await?;
    assert_eq!(house.state(LAMP).as_deref(), Some("unknown"));
    Ok(())
}

/// The device is in the home of somebody else as well, and stays there.
#[tokio::test]
async fn a_device_leaves_our_home_and_no_other() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let removed = house.matter.remove(LAMP).await?;
    assert_eq!(removed, Removed::Everywhere);
    assert!(!lamp.is_member() && lamp.has_other_home());

    // It does not say which of its homes we are, so nobody guesses.
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    lamp.hide(at(0, 0x3E, 5));
    let removed = house.matter.remove(LAMP).await?;
    assert_eq!(removed, Removed::OnlyHere);
    assert!(lamp.is_member() && lamp.has_other_home());
    assert_eq!(house.entities(), Vec::<String>::new());

    // It says that it has not done it.
    let mut memory = Memory::lamp()?;
    memory.attributes.insert(at(0, 0x3E, 5), Value::from(3_u8));
    let (house, lamp) = House::with(memory).await?;
    assert_eq!(house.matter.remove(LAMP).await?, Removed::OnlyHere);
    assert!(lamp.is_member() && lamp.has_other_home());
    Ok(())
}

/// A sensor that has just started does not know how warm it is yet. It is the
/// same sensor all the same, with the name a person has given it.
#[tokio::test]
async fn what_a_device_does_not_know_yet_keeps_its_name() -> TestResult {
    let id = "sensor.example_lamp_temperature";
    let warm = |value| [(0x402, 0, value)];
    let sensor = Memory::new(0xFFF1, 0x8000)?.with(1, &[0x0302], warm(Value::Signed(2100)));
    let (house, device) = House::with(sensor).await?;
    house.home.entities().rename(id, Some("Cellar"))?;
    let (folder, network) = house.stop().await?;
    device.set(at(1, 0x402, 0), Value::Null).await;
    let house = House::again(folder, network).await?;
    house.is(id, "unknown").await?;
    assert_eq!(house.attribute(id, "friendly_name"), json!("Cellar"));
    device.set(at(1, 0x402, 0), Value::Signed(900)).await;
    house.is(id, "9.0").await?;
    assert_eq!(house.attribute(id, "friendly_name"), json!("Cellar"));
    Ok(())
}

/// Somebody closes the page before the device has answered.
#[tokio::test]
async fn a_device_is_removed_even_if_nobody_waits() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    lamp.refuse(0x3E, 0x0A, NO_ANSWER);
    let removing = house.matter.remove(LAMP);
    let cut = tokio::time::timeout(Duration::from_millis(300), removing).await;
    assert!(cut.is_err());
    // The hub stops before the device has given up.
    let begin = std::time::Instant::now();
    let house = house.restart().await?;
    assert!(begin.elapsed() < Duration::from_secs(15));
    assert_eq!(house.matter.devices().await, []);
    assert_eq!(house.entities(), Vec::<String>::new());
    Ok(())
}

/// It says that it is there, answers, and ends the session, again and again.
#[tokio::test]
async fn a_device_that_ends_every_session_is_called_less_and_less() -> TestResult {
    let mut memory = Memory::lamp()?;
    memory.habits.insert(Habit::EndsAll);
    let (_house, lamp) = House::with(memory).await?;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let (full, resumed) = lamp.sessions();
    assert!((2..=4).contains(&(full + resumed)), "{full} {resumed}");
    Ok(())
}

/// The network fails for a moment. Somebody wants the door open, and gives up.
#[tokio::test]
async fn a_door_does_not_open_after_somebody_has_given_up() -> TestResult {
    let relay = Relay::new().await?;
    let mut lock = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x000A],
        [
            (0x101, 0, Value::from(1_u8)),
            (0x101, 0xFFFC, Value::from(0_u32)),
        ],
    );
    lock.seen_at = Some(relay.address);
    let house = House::new().await?;
    let device = Device::start(lock, &house.network).await?;
    relay.leads_to(device.address()?);
    house.matter.add(DIGITS).await?;
    let id = "lock.example_lamp";
    house.is(id, "locked").await?;
    relay.cut(true);
    let unlock = house.call("lock.unlock", json!({"entity_id": id}));
    let given_up = tokio::time::timeout(Duration::from_secs(1), unlock).await;
    assert!(given_up.is_err());
    relay.cut(false);
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_eq!(device.heard(), []);
    // The next one is for somebody who waits.
    house.call("lock.unlock", json!({"entity_id": id})).await?;
    house.is(id, "unlocked").await?;
    assert_eq!(device.heard().len(), 1);
    Ok(())
}

/// A sensor is busy when it is asked, and says so. It still has what it had.
#[tokio::test]
async fn what_a_busy_device_does_not_tell_stays() -> TestResult {
    let id = "sensor.example_lamp_temperature";
    let warm = [(0x402, 0, Value::Signed(2100))];
    let sensor = Memory::new(0xFFF1, 0x8000)?.with(1, &[0x0302], warm);
    let (house, device) = House::with(sensor.talkative()).await?;
    house.home.entities().rename(id, Some("Cellar"))?;
    device.hide(at(1, 0x402, 0));
    device.forget_sessions();
    house.is(id, "unknown").await?;
    assert_eq!(house.attribute(id, "friendly_name"), json!("Cellar"));
    // Now it does not even say of what it is made. That is no answer at all.
    device.hide_nothing();
    device.hide(at(0, 0x1D, 3));
    let (full, _) = device.sessions();
    device.forget_sessions();
    until(|| device.sessions().0 > full).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(house.entities(), [id]);
    device.hide_nothing();
    house.is(id, "21.0").await?;
    assert_eq!(house.attribute(id, "friendly_name"), json!("Cellar"));
    Ok(())
}

/// The network fails while a command is on its way, and the device has had to
/// be called often before. Whoever has given the command is told soon.
#[tokio::test]
async fn a_command_does_not_wait_for_a_pause() -> TestResult {
    let relay = Relay::new().await?;
    let mut memory = Memory::lamp()?.talkative();
    memory.seen_at = Some(relay.address);
    let house = House::new().await?;
    let lamp = Device::start(memory, &house.network).await?;
    relay.leads_to(lamp.address()?);
    house.matter.add(DIGITS).await?;
    let all = house.network.changes().borrow().clone();
    let ((kind, instance), there) = all.into_iter().next().ok_or("nobody is there")?;
    for count in 1..=4 {
        house.network.is_gone(kind, &instance);
        tokio::time::sleep(Duration::from_millis(100)).await;
        house.network.announce(kind, there.clone());
        until(|| lamp.sessions() == (1, count)).await?;
    }
    // The hub has the last session as well.
    tokio::time::sleep(Duration::from_millis(500)).await;
    house.is(LAMP, "off").await?;

    // It ends the session in the middle, and is called again at once. Nobody
    // sees that.
    lamp.refuse(6, 1, NO_ANSWER);
    let on = house.call("light.turn_on", json!({"entity_id": LAMP}));
    let end = async {
        until(|| !lamp.heard().is_empty()).await?;
        lamp.end_sessions().await;
        lamp.refuse(6, 1, 0);
        while lamp.sessions() == (1, 4) {
            assert_eq!(house.state(LAMP).as_deref(), Some("off"));
            tokio::task::yield_now().await;
        }
        TestResult::Ok(())
    };
    let (on, end) = tokio::join!(on, end);
    end?;
    on?;
    house.is(LAMP, "on").await?;

    relay.cut(true);
    let begin = std::time::Instant::now();
    let on = house.call("light.turn_on", json!({"entity_id": LAMP}));
    assert!(on.await.is_err());
    assert!(begin.elapsed() < Duration::from_secs(12));
    Ok(())
}

/// It is back, and nobody has noticed that yet.
#[tokio::test]
async fn a_device_that_is_back_is_told_that_it_is_removed() -> TestResult {
    let relay = Relay::new().await?;
    let mut memory = Memory::lamp()?.talkative();
    memory.seen_at = Some(relay.address);
    let house = House::new().await?;
    let lamp = Device::start(memory, &house.network).await?;
    relay.leads_to(lamp.address()?);
    house.matter.add(DIGITS).await?;
    relay.cut(true);
    house.is(LAMP, "unavailable").await?;
    relay.cut(false);
    assert_eq!(house.matter.remove(LAMP).await?, Removed::Everywhere);
    assert!(!lamp.is_member());
    Ok(())
}

/// A subscription only tells what changes. What was not said is asked for.
#[tokio::test]
async fn what_a_device_was_too_busy_to_say_is_asked_for_again() -> TestResult {
    let id = "sensor.example_lamp_temperature";
    let warm = [(0x402, 0, Value::Signed(2100))];
    let sensor = Memory::new(0xFFF1, 0x8000)?.with(1, &[0x0302], warm);
    let (house, device) = House::with(sensor.talkative()).await?;
    device.hide(at(1, 0x402, 0));
    device.forget_sessions();
    house.is(id, "unknown").await?;
    let sessions = device.sessions();
    // It is still busy when it is asked for the first time.
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(house.state(id).as_deref(), Some("unknown"));
    device.hide_nothing();
    house.is(id, "21.0").await?;
    assert_eq!(device.sessions(), sessions);
    Ok(())
}

/// The features of a lock say whether there is a contact at its door.
#[tokio::test]
async fn a_busy_lock_keeps_the_contact_of_its_door() -> TestResult {
    let id = "binary_sensor.example_lamp_door";
    let lock = Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x000A],
        [
            (0x101, 0, Value::from(1_u8)),
            (0x101, 3, Value::from(1_u8)),
            (0x101, 0xFFFC, Value::from(0x20_u32)),
        ],
    );
    let (house, device) = House::with(lock.talkative()).await?;
    house.home.entities().rename(id, Some("Front door"))?;
    device.hide(at(1, 0x101, 0xFFFC));
    let (full, _) = device.sessions();
    device.forget_sessions();
    until(|| device.sessions().0 > full).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(house.entities().iter().any(|one| one == id));
    device.hide_nothing();
    house.is(id, "off").await?;
    assert_eq!(house.attribute(id, "friendly_name"), json!("Front door"));
    Ok(())
}

/// Nobody has noticed that the lamp has started again when somebody removes it.
#[tokio::test]
async fn a_lamp_that_has_started_again_hears_that_it_is_removed() -> TestResult {
    let (house, lamp) = House::with(Memory::lamp()?).await?;
    let lamp = Device::start(lamp.stop().await?, &house.network).await?;
    assert_eq!(house.matter.remove(LAMP).await?, Removed::Everywhere);
    assert!(!lamp.is_member());
    Ok(())
}

fn lock() -> TestResult<Memory> {
    Ok(Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x000A],
        [
            (0x101, 0, Value::from(1_u8)),
            (0x101, 0xFFFC, Value::from(0_u32)),
        ],
    ))
}

/// The lock opens, and its answer gets lost. Then somebody locks it by hand.
/// Whoever has given the order is told that nobody knows, and it is over.
#[tokio::test]
async fn an_order_for_a_lock_is_for_now() -> TestResult {
    let (house, device) = House::with(lock()?.talkative()).await?;
    let id = "lock.example_lamp";
    let unlock = json!({"entity_id": id});
    device.refuse(0x101, 1, NO_ANSWER);
    let begin = std::time::Instant::now();
    let by_hand = async {
        until(|| !device.heard().is_empty()).await?;
        device.set(at(1, 0x101, 0), Value::from(2_u8)).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        device.set(at(1, 0x101, 0), Value::from(1_u8)).await;
        device.refuse(0x101, 1, 0);
        TestResult::Ok(())
    };
    let (told, locked) = tokio::join!(house.call("lock.unlock", unlock.clone()), by_hand);
    let took = begin.elapsed();
    locked?;
    let why = told.err().ok_or("nobody has heard that")?.to_string();
    assert!(
        why.contains("nobody knows whether it has done that"),
        "{why}"
    );
    assert!(why.contains("Look at the door"), "{why}");
    assert!(took < Duration::from_secs(15), "{took:?}");
    device.end_sessions().await;
    let before = device.sessions();
    until(|| device.sessions() != before).await?;
    house.is(id, "locked").await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(device.heard().len(), 1);
    assert_eq!(house.state(id).as_deref(), Some("locked"));
    // The next one is another one.
    house.call("lock.unlock", unlock).await?;
    house.is(id, "unlocked").await?;
    assert_eq!(device.heard().len(), 2);
    Ok(())
}

/// The lock cannot be reached, and says that it is slow, so that everything is
/// tried again for half a minute. An order that could not be done is not done
/// later.
#[tokio::test]
async fn an_order_for_a_lock_that_could_not_be_done_is_over() -> TestResult {
    let relay = Relay::new().await?;
    let mut memory = lock()?.patient();
    memory.seen_at = Some(relay.address);
    let house = House::new().await?;
    let device = Device::start(memory, &house.network).await?;
    relay.leads_to(device.address()?);
    house.matter.add(DIGITS).await?;
    let unlock = json!({"entity_id": "lock.example_lamp"});
    relay.cut(true);
    let begin = std::time::Instant::now();
    let told = house.call("lock.unlock", unlock.clone()).await;
    let took = begin.elapsed();
    assert!(told.is_err());
    assert!(took < Duration::from_secs(15), "{took:?}");
    relay.cut(false);
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(device.heard(), []);
    house.is("lock.example_lamp", "locked").await?;
    house.call("lock.unlock", unlock).await?;
    house.is("lock.example_lamp", "unlocked").await
}

/// Some bridges have a name for something and never say it. The rest of what
/// they have is there all the same.
#[tokio::test]
async fn what_a_device_can_never_say_hides_nothing_else() -> TestResult {
    let mut memory = Memory::new(0xFFF1, 0x8000)?.with(1, &[0x000E], []);
    for number in 10..13 {
        let own = [
            (6, 0, Value::Bool(true)),
            (0x39, 3, Value::from("Bulb")),
            (0x39, 5, Value::from(format!("Lamp {number}").as_str())),
        ];
        memory = memory.with(number, &[0x0100, 0x0013], own);
    }
    // FAILURE is what connectedhomeip says for it.
    memory.hides.insert(at(11, 0x39, 3), 0x01);
    let (house, _device) = House::with(memory).await?;
    let ids = ["light.lamp_10", "light.lamp_11", "light.lamp_12"];
    assert_eq!(house.entities(), ids);
    let all = house.matter.devices().await;
    assert!(all.iter().all(|one| one.is_there));
    Ok(())
}

/// What a device cannot say does not keep the rest from being asked for, and
/// it is not asked for ever: a device with a battery wakes up for that.
#[tokio::test]
async fn everything_a_device_did_not_say_has_its_turn() -> TestResult {
    let id = "sensor.example_lamp_temperature";
    let odd = (0..20).map(|number| (0x400, 0x1000 + number, Value::from(1_u8)));
    let warm = [(0x402, 0, Value::Signed(2100))];
    let sensor = Memory::new(0xFFF1, 0x8000)?.with(1, &[0x0302], warm.into_iter().chain(odd));
    let (house, device) = House::with(sensor.talkative()).await?;
    let before = device.questions().len();
    for number in 0..20 {
        device.hide(at(1, 0x400, 0x1000 + number));
    }
    device.hide(at(1, 0x402, 0));
    device.forget_sessions();
    house.is(id, "unknown").await?;
    device.hide_nothing();
    for number in 0..20 {
        device.hide(at(1, 0x400, 0x1000 + number));
    }
    // Behind the first nine and the second nine, in the third question.
    house.is(id, "21.0").await?;
    assert_eq!(device.questions().split_off(before), [9, 9, 3]);
    Ok(())
}

/// It says nothing by itself for a minute, and is busy when it is asked for
/// the first time. That does not end it.
#[tokio::test]
async fn a_quiet_device_that_is_still_busy_is_asked_again() -> TestResult {
    let warm = [(0x402, 0, Value::Signed(2100))];
    let mut sensor = Memory::new(0xFFF1, 0x8000)?.with(1, &[0x0302], warm);
    sensor.hides.insert(at(1, 0x402, 0), 0x9C);
    let (house, device) = House::with(sensor).await?;
    let before = device.questions().len();
    until(|| device.questions().len() > before).await?;
    device.hide_nothing();
    house.is("sensor.example_lamp_temperature", "21.0").await
}

/// A bridge that has just started does not know yet what is behind it, and
/// says FAILURE. The home does not take that for an answer: nothing loses the
/// name that somebody has given it.
#[tokio::test]
async fn a_device_that_cannot_say_its_parts_keeps_them() -> TestResult {
    let (house, device) = House::with(Memory::lamp()?.talkative()).await?;
    house.home.entities().rename(LAMP, Some("Reading lamp"))?;
    for unsaid in [at(0, 0x1D, 3), at(1, 0x1D, 0)] {
        device.hide_with(unsaid, 0x01);
        let (full, _) = device.sessions();
        device.forget_sessions();
        until(|| device.sessions().0 > full).await?;
        house.is(LAMP, "unavailable").await?;
        assert_eq!(house.entities(), [LAMP]);
        device.hide_nothing();
        house.is(LAMP, "off").await?;
        assert_eq!(
            house.attribute(LAMP, "friendly_name"),
            json!("Reading lamp")
        );
    }
    Ok(())
}

/// Some bridges never say what their locks can do. A contact that was there
/// stays, and shows how the door is now, also after the hub has started again.
#[tokio::test]
async fn a_lock_that_does_not_say_what_it_can_do_keeps_the_contact() -> TestResult {
    let id = "binary_sensor.example_lamp_door";
    let (contact, features) = (at(1, 0x101, 3), at(1, 0x101, 0xFFFC));
    let mut memory = lock()?.talkative();
    let own = [(contact, 1_u8), (features, 0x20)];
    let own = own.map(|(at, number)| (at, Value::from(number)));
    memory.attributes.extend(own);
    let (house, device) = House::with(memory).await?;
    house.is(id, "off").await?;
    house.home.entities().rename(id, Some("Front door"))?;
    device.hide_with(features, 0x01);
    let (full, _) = device.sessions();
    device.forget_sessions();
    until(|| device.sessions().0 > full && device.is_watched()).await?;
    device.set(contact, Value::from(0_u8)).await;
    house.is(id, "on").await?;
    // Now the home does not know what the lock has said before.
    let house = house.restart().await?;
    house.is("lock.example_lamp", "locked").await?;
    assert_eq!(house.state(id).as_deref(), Some("unavailable"));
    device.hide_nothing();
    house.is(id, "on").await?;
    assert_eq!(house.attribute(id, "friendly_name"), json!("Front door"));
    Ok(())
}

/// The lock was opened by hand, and it cannot say that. Nobody reads that the
/// door is locked.
#[tokio::test]
async fn a_lock_that_cannot_say_how_it_is_is_not_locked() -> TestResult {
    let (house, device) = House::with(lock()?.talkative()).await?;
    let (id, state) = ("lock.example_lamp", at(1, 0x101, 0));
    house.is(id, "locked").await?;
    let sessions = device.sessions();
    device.hide_with(state, 0x01);
    device.set(state, Value::from(2_u8)).await;
    house.is(id, "unknown").await?;
    device.hide_nothing();
    house.is(id, "unlocked").await?;
    assert_eq!(device.sessions(), sessions);
    Ok(())
}
