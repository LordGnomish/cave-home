// SPDX-License-Identifier: Apache-2.0
//! A finger on a slider.

use crate::point::Obeys;
use crate::support::{Changes, House, TestResult, within};
use futures_util::future::join_all;
use serde_json::{Value, json};
use std::time::Duration;

/// Fifty places of the finger while the access point is busy with the first
/// one: only the last one goes out after it.
#[tokio::test]
async fn a_slider_does_not_queue_fifty_requests() -> TestResult {
    let house = House::start().await?;
    house
        .point
        .behave(|manners| manners.slow_command = Duration::from_millis(300));
    let id = "light.kitchen_ceiling";
    let moves = (1..=50).map(|percent| {
        let house = &house;
        async move {
            // In the order of the finger.
            tokio::time::sleep(Duration::from_millis(2 * percent)).await;
            let data = json!({ "brightness_pct": percent });
            house.call("light.turn_on", id, data).await
        }
    });
    for answer in within(join_all(moves)).await? {
        answer?;
    }
    let written = house.point.commands("Kitchen ceiling");
    assert!(written.len() <= 4, "{written:?}");
    assert_eq!(written.last(), Some(&(17, "50".to_owned())));
    house.until_has(id, "brightness", &json!(128)).await?;
    house.stop().await
}

/// Everybody whose place was passed over hears how the last one went.
#[tokio::test]
async fn all_of_them_hear_that_it_has_failed() -> TestResult {
    let house = House::start().await?;
    house.point.behave(|manners| {
        manners.slow_command = Duration::from_millis(100);
        manners.obeys = Obeys::Not;
    });
    let id = "cover.kitchen_blind";
    let moves = (0..20).map(|position| {
        let data = json!({ "position": position });
        house.refused("cover.set_cover_position", id, data)
    });
    for why in within(join_all(moves)).await? {
        assert!(why?.contains("refused"));
    }
    assert!(house.point.commands("Kitchen blind").len() <= 3);
    house.stop().await
}

/// The slats and the height are two sliders: one does not take the place of
/// the other. A stop takes the place of a height that still waits.
#[tokio::test]
async fn what_belongs_to_another_slider_is_not_passed_over() -> TestResult {
    let house = House::start().await?;
    house
        .point
        .behave(|manners| manners.slow_command = Duration::from_millis(100));
    let id = "cover.kitchen_blind";
    let (first, second, slats, stop) = tokio::join!(
        house.call("cover.set_cover_position", id, json!({ "position": 10 })),
        house.call("cover.set_cover_position", id, json!({ "position": 20 })),
        house.call(
            "cover.set_cover_tilt_position",
            id,
            json!({ "tilt_position": 30 })
        ),
        house.call("cover.stop_cover", id, Value::Null),
    );
    first?;
    second?;
    slats?;
    stop?;
    let mut written = house.point.commands("Kitchen blind");
    written.sort();
    let expected = [(33, "0"), (35, "90"), (36, "70")];
    assert_eq!(written, expected.map(|(at, value)| (at, value.to_owned())));
    house.stop().await
}

/// One person switches the heating off while another one chooses how warm it
/// is to be: both of them get what they want.
#[tokio::test]
async fn off_and_a_temperature_are_two_wishes() -> TestResult {
    let house = House::start().await?;
    house
        .point
        .behave(|manners| manners.slow_command = Duration::from_millis(100));
    let id = "climate.living_room_heating";
    let warm = |degrees| {
        let data = json!({ "temperature": degrees });
        house.call("climate.set_temperature", id, data)
    };
    let (first, off, last, eco) = tokio::join!(
        warm(19),
        house.call("climate.turn_off", id, Value::Null),
        warm(20),
        house.call(
            "climate.set_preset_mode",
            id,
            json!({ "preset_mode": "eco" })
        ),
    );
    first?;
    off?;
    last?;
    eco?;
    let written = house.point.commands("Living room heating");
    for command in [(66, "0"), (320, "20.0"), (58, "1")] {
        let command = (command.0, command.1.to_owned());
        assert!(written.contains(&command), "{command:?}: {written:?}");
    }
    house.stop().await
}

/// Each press of a button counts.
#[tokio::test]
async fn presses_are_not_passed_over() -> TestResult {
    let house = House::start().await?;
    house
        .point
        .behave(|manners| manners.slow_command = Duration::from_millis(50));
    let id = "button.stairs_light";
    let presses = (0..5).map(|_| house.call("button.press", id, Value::Null));
    for answer in within(join_all(presses)).await? {
        answer?;
    }
    assert_eq!(house.point.commands("Stairs light").len(), 5);
    // A rule hears of each.
    house
        .until("it is shown", || house.state(id) != "unknown")
        .await?;
    let shown = Changes::of(&house.home, id);
    for count in 1..=3 {
        house.call("button.press", id, Value::Null).await?;
        house
            .until("one more", || shown.so_far().len() == count)
            .await?;
    }
    house.stop().await
}
