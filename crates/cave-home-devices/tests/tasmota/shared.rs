// SPDX-License-Identifier: Apache-2.0
//! A last will is that of a topic. When it says that a device has gone there
//! can still be one: another one with the same topic, or the same one when
//! somebody else has taken its last will away. It is still in the home.

use crate::device::{Device, FAREWELLS, Farewell, Plugged, lamp};
use crate::log::Log;
use crate::support::{Changes, Hub, Scratch, TestError, TestResult};
use cave_home_hub::State;
use futures::future::try_join_all;
use serde_json::json;
use std::time::Duration;

/// A lamp at the porch, which is off.
fn porch() -> Device {
    Device {
        topic: "porch".to_owned(),
        name: "Porch".to_owned(),
        ..lamp()
    }
}

/// Another one in the garden, which is on. Somebody has typed in the topic of
/// the first one, from the same instructions.
fn garden() -> Device {
    Device {
        address: "00:00:5E:00:53:0B".to_owned(),
        name: "Garden".to_owned(),
        outputs: vec![true],
        ..porch()
    }
}

/// `lamp` is in the home by itself: under its own name and as it is, it is
/// heard when somebody presses its button, and it hears what the home wants.
/// Nobody waits for its regular report, which it does not send here.
async fn works(hub: &Hub, lamp: &mut Plugged, like: &Device) -> TestResult {
    let is = |hub: &Hub, is_on: bool| {
        let looks = |state: State| {
            let expected = if is_on { "on" } else { "off" };
            state.name() == like.name && state.state == expected
        };
        hub.first_output_of(&like.address).is_some_and(looks)
    };
    let (name, is_on) = (&like.name, like.outputs[0]);
    hub.until(&format!("{name} as it is"), |hub| is(hub, is_on))
        .await?;
    lamp.press(0)?;
    hub.until(&format!("a press on {name}"), |hub| is(hub, !is_on))
        .await?;
    lamp.commands_so_far();
    let state = hub.first_output_of(&like.address).ok_or("no state")?;
    hub.call("switch.toggle", &state.entity_id, json!({}))
        .await?;
    lamp.command().await?;
    hub.until(&format!("{name} as it was"), |hub| is(hub, is_on))
        .await
}

/// Long enough for an answer to come after that of another lamp.
const SLOW: Duration = Duration::from_millis(100);

/// The two lamps, of which one is slow. The home takes the other one for the
/// device at their topic.
fn two_lamps(is_second_slow: bool) -> [Device; 2] {
    let (mut first, mut second) = (porch(), garden());
    if is_second_slow {
        second.takes = SLOW;
    } else {
        first.takes = SLOW;
    }
    [first, second]
}

/// Both of them are at the porch, the log says so, and they have answered
/// everything they are asked for.
async fn at_one_topic(
    hub: &Hub,
    log: &Log,
    [first, second]: &[Device; 2],
) -> Result<[Plugged; 2], TestError> {
    let mut both = [first.plug_in(hub).await?, second.plug_in(hub).await?];
    assert!(log.line(1).await?.starts_with("two devices have the topic"));
    for one in &mut both {
        one.is_asked("Status", "11").await?;
        one.is_asked("Status", "5").await?;
    }
    Ok(both)
}

/// The household does what the log says, and gives one of them another topic.
async fn both_work_after_the_correction(leaves: Farewell) -> TestResult {
    for is_second_slow in [false, true] {
        let (log, _listening) = Log::new();
        let scratch = Scratch::new()?;
        let hub = Hub::start(&scratch).await?;
        let lamps = two_lamps(is_second_slow);
        let [mut porch, garden] = at_one_topic(&hub, &log, &lamps).await?;
        let [first, second] = &lamps;
        let garden = garden.gets_topic("garden", leaves).await?;
        let mut garden = garden.plug_in(&hub).await?;
        works(&hub, &mut garden, second).await?;
        works(&hub, &mut porch, first).await?;
        assert_eq!(log.lines().len(), 1, "{:?}", log.lines());
        hub.stop().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_lamp_stays_when_the_other_one_takes_the_last_will_away() -> TestResult {
    both_work_after_the_correction(FAREWELLS[0]).await
}

#[tokio::test]
async fn a_lamp_stays_when_the_other_one_takes_the_last_will_away_and_is_cut_off() -> TestResult {
    both_work_after_the_correction(FAREWELLS[1]).await
}

#[tokio::test]
async fn a_lamp_stays_when_the_other_one_says_that_it_is_offline() -> TestResult {
    both_work_after_the_correction(FAREWELLS[2]).await
}

#[tokio::test]
async fn a_lamp_stays_when_the_other_one_is_cut_off() -> TestResult {
    both_work_after_the_correction(FAREWELLS[3]).await
}

#[tokio::test]
async fn a_lamp_stays_when_the_other_one_goes_without_a_word() -> TestResult {
    both_work_after_the_correction(FAREWELLS[4]).await
}

/// There can be more than two. The third one goes without a word, and the home
/// has its name for the one that answers first, because it has answered last.
#[tokio::test]
async fn a_name_goes_with_the_lamp_it_belongs_to() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let third = Device {
        address: "00:00:5E:00:53:0C".to_owned(),
        name: "Shelf".to_owned(),
        takes: SLOW,
        ..porch()
    };
    let _others = at_one_topic(&hub, &log, &[porch(), garden()]).await?;
    let mut shelf = third.plug_in(&hub).await?;
    shelf.is_asked("Status", "11").await?;
    shelf.is_asked("Status", "5").await?;
    let called_shelf = |hub: &Hub| {
        let states = hub.home.states().all(None).into_iter();
        states.filter(|state| state.name() == "Shelf").count()
    };
    assert_eq!(called_shelf(&hub), 1);
    assert!(hub.first_output_of(&third.address).is_none());

    let shelf = shelf.gets_topic("shelf", FAREWELLS[4]).await?;
    let mut shelf = shelf.plug_in(&hub).await?;
    works(&hub, &mut shelf, &third).await?;
    hub.until("one shelf", |hub| called_shelf(hub) == 1).await?;
    hub.stop().await
}

/// Nobody has corrected anything. One of the two is switched off at the wall.
#[tokio::test]
async fn a_lamp_stays_when_the_other_one_has_no_power() -> TestResult {
    for is_second_slow in [false, true] {
        let (log, _listening) = Log::new();
        let scratch = Scratch::new()?;
        let hub = Hub::start(&scratch).await?;
        let lamps = two_lamps(is_second_slow);
        let [mut porch, garden] = at_one_topic(&hub, &log, &lamps).await?;
        let [first, second] = &lamps;
        garden.unplug().await?;
        works(&hub, &mut porch, first).await?;
        let other = hub.first_output_of(&second.address);
        let is_away = other.is_none_or(|state| state.state == "unavailable");
        assert!(is_away, "the other one is still shown");
        hub.stop().await?;
    }
    Ok(())
}

/// Two lamps change places. Each of them is back at the topic of the other
/// while the home still waits for what was there before.
async fn both_work_after_they_swap(leaves: Farewell, is_second_slow: bool) -> TestResult {
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let [first, second] = two_lamps(is_second_slow);
    let second = Device {
        topic: "garden".to_owned(),
        ..second
    };
    let mut porch = first.plug_in(&hub).await?;
    let mut garden = second.plug_in(&hub).await?;
    works(&hub, &mut porch, &first).await?;
    works(&hub, &mut garden, &second).await?;

    let porch = porch.gets_topic("garden", leaves).await?;
    let garden = garden.gets_topic("porch", leaves).await?;
    let mut porch = porch.plug_in(&hub).await?;
    let mut garden = garden.plug_in(&hub).await?;
    works(&hub, &mut porch, &first).await?;
    works(&hub, &mut garden, &second).await?;
    assert_eq!(hub.ids(), ["switch.garden", "switch.porch"], "{leaves:?}");
    hub.stop().await
}

#[tokio::test]
async fn lamps_that_swap_their_topics_are_both_in_the_home() -> TestResult {
    let (log, _listening) = Log::new();
    let homes = FAREWELLS.into_iter().flat_map(|leaves| {
        [false, true].map(|is_second_slow| both_work_after_they_swap(leaves, is_second_slow))
    });
    try_join_all(homes).await?;
    assert_eq!(log.lines(), [""; 0]);
    Ok(())
}

/// Clearing what the broker keeps is a remedy that the documentation names for
/// lamps that switch by themselves (MQTT, "Clearing Retained Messages").
#[tokio::test]
async fn a_lamp_whose_last_will_somebody_has_cleared_is_still_in_the_home() -> TestResult {
    let (log, _listening) = Log::new();
    let scratch = Scratch::new()?;
    let hub = Hub::start(&scratch).await?;
    let mut lamp = porch().plug_in(&hub).await?;
    works(&hub, &mut lamp, &porch()).await?;
    let mut changes = Changes::of(&hub.home);
    hub.says_for_later("tele/porch/LWT", "").await?;
    hub.until_it_is("switch.porch", "unavailable").await?;
    works(&hub, &mut lamp, &porch()).await?;
    let states = changes.so_far("switch.porch");
    assert_eq!(states, ["unavailable", "unknown", "off", "on", "off"]);
    assert_eq!(log.lines(), [""; 0]);
    hub.stop().await
}
