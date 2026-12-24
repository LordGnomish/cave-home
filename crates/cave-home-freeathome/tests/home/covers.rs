// SPDX-License-Identifier: Apache-2.0
//! Blinds, shutters, windows and awnings: free@home counts from open to
//! closed, the home from closed to open.

use crate::support::{Changes, House, TestResult};
use serde_json::{Value, json};

#[tokio::test]
async fn a_cover_looks_as_in_home_assistant() -> TestResult {
    let house = House::start().await?;
    let names = [
        "device_class",
        "current_position",
        "current_tilt_position",
        "is_closed",
        "supported_features",
    ];
    for (id, class, position, tilt, is_closed, features) in [
        ("cover.kitchen_blind", "blind", 70, json!(0), false, 191),
        ("cover.bedroom_shutter", "shutter", 0, Value::Null, true, 15),
        ("cover.terrace_awning", "awning", 0, Value::Null, true, 15),
        ("cover.roof_window", "window", 100, Value::Null, false, 15),
    ] {
        assert_eq!(
            house.attributes(id, &names),
            json!({
                "device_class": class, "current_position": position, "current_tilt_position": tilt,
                "is_closed": is_closed, "supported_features": features,
            }),
            "{id}"
        );
    }
    // Where the slats are open and where they are closed.
    let slats = ["open_tilt_position", "closed_tilt_positions"];
    for (id, open, closed) in [
        ("cover.kitchen_blind", json!(100), json!([0])),
        ("cover.bedroom_shutter", Value::Null, Value::Null),
    ] {
        assert_eq!(
            house.attributes(id, &slats),
            json!({ "open_tilt_position": open, "closed_tilt_positions": closed }),
            "{id}"
        );
    }
    house.stop().await
}

#[tokio::test]
async fn a_blind_opens_and_closes_and_stops() -> TestResult {
    let house = House::start().await?;
    let id = "cover.bedroom_shutter";
    let changes = Changes::of(&house.home, id);
    house.call("cover.open_cover", id, Value::Null).await?;
    house.until_state(id, "opening").await?;
    house.point.says("Bedroom shutter", 289, "40.3")?;
    house.until_has(id, "current_position", &json!(60)).await?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    house.until_state(id, "open").await?;
    house.call("cover.close_cover", id, Value::Null).await?;
    house.until_state(id, "closing").await?;
    house.point.says("Bedroom shutter", 289, "100")?;
    house.point.says("Bedroom shutter", 288, "1")?;
    house.until_state(id, "closed").await?;
    assert_eq!(
        house.point.commands("Bedroom shutter"),
        [(32, "0"), (33, "0"), (32, "1")].map(|(pairing, value)| (pairing, value.to_owned()))
    );
    let mut states = changes.so_far();
    states.dedup();
    assert_eq!(states, ["opening", "open", "closing", "closed"]);
    house.stop().await
}

#[tokio::test]
async fn positions_and_slats_go_the_other_way_round() -> TestResult {
    let house = House::start().await?;
    let id = "cover.kitchen_blind";
    for (service, data, written) in [
        (
            "cover.set_cover_position",
            json!({ "position": 25 }),
            (35, "75"),
        ),
        (
            "cover.set_cover_position",
            json!({ "position": "100" }),
            (35, "0"),
        ),
        (
            "cover.set_cover_tilt_position",
            json!({ "tilt_position": 10 }),
            (36, "90"),
        ),
    ] {
        house.call(service, id, data).await?;
        let last = house.point.commands("Kitchen blind").pop();
        assert_eq!(last, Some((written.0, written.1.to_owned())));
    }
    house
        .until_has(id, "current_tilt_position", &json!(10))
        .await?;
    // A shutter has no slats.
    let id = "cover.bedroom_shutter";
    let data = json!({ "tilt_position": 10 });
    let why = house
        .refused("cover.set_cover_tilt_position", id, data)
        .await?;
    assert!(why.contains("cannot do that"), "{why}");
    house.stop().await
}

/// An awning that is out is open, and moves up to close.
#[tokio::test]
async fn an_awning_counts_from_in_to_out() -> TestResult {
    let house = House::start().await?;
    let id = "cover.terrace_awning";
    let moves = |pairing, value: &str| Some((pairing, value.to_owned()));
    house.call("cover.open_cover", id, Value::Null).await?;
    assert_eq!(
        house.point.commands("Terrace awning").pop(),
        moves(35, "100")
    );
    house.until_state(id, "opening").await?;
    house.point.says("Terrace awning", 289, "100")?;
    house.point.says("Terrace awning", 288, "1")?;
    house.until_state(id, "open").await?;
    house.until_has(id, "current_position", &json!(100)).await?;
    let data = json!({ "position": 30 });
    house.call("cover.set_cover_position", id, data).await?;
    assert_eq!(
        house.point.commands("Terrace awning").pop(),
        moves(35, "30")
    );
    house.until_state(id, "closing").await?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    assert_eq!(house.point.commands("Terrace awning").pop(), moves(33, "0"));
    house.call("cover.close_cover", id, Value::Null).await?;
    assert_eq!(house.point.commands("Terrace awning").pop(), moves(35, "0"));
    house.stop().await
}

/// To a blind that stands still, a stop would be one step of the slats.
#[tokio::test]
async fn a_blind_that_stands_still_is_not_stopped() -> TestResult {
    let house = House::start().await?;
    let id = "cover.kitchen_blind";
    house.call("cover.stop_cover", id, Value::Null).await?;
    assert_eq!(house.point.commands("Kitchen blind"), []);
    // Somebody at the wall has it go down: that can be stopped from here.
    house.point.says("Kitchen blind", 288, "3")?;
    house.until_state(id, "closing").await?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    let written = house.point.commands("Kitchen blind");
    assert_eq!(written, [(33, "0".to_owned())]);
    house.until_state(id, "open").await?;
    // It has been told to move and has not said yet that it does.
    house
        .point
        .behave(|manners| manners.obeys = crate::point::Obeys::Silently);
    house.call("cover.open_cover", id, Value::Null).await?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    let written = house.point.commands("Kitchen blind");
    let expected = [(33, "0"), (32, "0"), (33, "0")];
    assert_eq!(written, expected.map(|(at, value)| (at, value.to_owned())));
    house.stop().await
}

#[tokio::test]
async fn a_toggle_goes_the_other_way() -> TestResult {
    let house = House::start().await?;
    let id = "cover.living_room_shutter";
    let toggle = async || {
        house.call("cover.toggle", id, Value::Null).await?;
        let last = house.point.commands("Living room shutter").pop();
        last.ok_or_else(|| crate::support::TestError::from("no command"))
    };
    let does = |pairing, value: &str| (pairing, value.to_owned());
    // Open: close it.
    assert_eq!(toggle().await?, does(32, "1"));
    house.until_state(id, "closing").await?;
    // On its way: stop it.
    assert_eq!(toggle().await?, does(33, "0"));
    house.point.says("Living room shutter", 289, "50")?;
    house.until_has(id, "current_position", &json!(50)).await?;
    // It was closing, so now it opens.
    house.until_state(id, "open").await?;
    assert_eq!(toggle().await?, does(32, "0"));
    house.until_state(id, "opening").await?;
    house.point.says("Living room shutter", 289, "100")?;
    house.point.says("Living room shutter", 288, "1")?;
    house.until_state(id, "closed").await?;
    assert_eq!(toggle().await?, does(32, "0"));
    house.stop().await
}

/// The slats have services of their own to open and to close.
#[tokio::test]
async fn slats_open_and_close() -> TestResult {
    let house = House::start().await?;
    let id = "cover.kitchen_blind";
    for (service, value, tilt) in [
        ("cover.open_cover_tilt", "0", 100),
        ("cover.close_cover_tilt", "100", 0),
        ("cover.toggle_cover_tilt", "0", 100),
    ] {
        house.call(service, id, Value::Null).await?;
        let last = house.point.commands("Kitchen blind").pop();
        assert_eq!(last, Some((36, value.to_owned())));
        house
            .until_has(id, "current_tilt_position", &json!(tilt))
            .await?;
    }
    house.stop().await
}

/// Nobody hears that it moves, because the connection is dead and nobody has
/// noticed yet. It can be stopped for as long as it may move.
#[tokio::test]
async fn a_blind_that_says_nothing_can_be_stopped() -> TestResult {
    let house = House::start().await?;
    let id = "cover.bedroom_shutter";
    house
        .point
        .behave(|manners| manners.obeys = crate::point::Obeys::Silently);
    house.call("cover.open_cover", id, Value::Null).await?;
    tokio::time::sleep(std::time::Duration::from_millis(3200)).await;
    house.call("cover.stop_cover", id, Value::Null).await?;
    let written = || house.point.commands("Bedroom shutter");
    assert_eq!(written().pop(), Some((33, "0".to_owned())));
    assert_eq!(written().len(), 2);
    // It has moved, and says that it is there.
    house.call("cover.open_cover", id, Value::Null).await?;
    house.point.says("Bedroom shutter", 288, "2")?;
    house.until_state(id, "opening").await?;
    house.point.says("Bedroom shutter", 289, "0")?;
    house.point.says("Bedroom shutter", 288, "1")?;
    house.until_state(id, "open").await?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    assert_eq!(written().len(), 3);
    // It says where it is before it says that it moves.
    house.call("cover.close_cover", id, Value::Null).await?;
    house.point.says("Bedroom shutter", 289, "3")?;
    house.until_has(id, "current_position", &json!(97)).await?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    assert_eq!(written().len(), 5);
    // It is asked to and says some time later that it stands still.
    house.call("cover.open_cover", id, Value::Null).await?;
    tokio::time::sleep(std::time::Duration::from_millis(3200)).await;
    house.point.says("Bedroom shutter", 288, "1")?;
    house.until_heard().await?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    assert_eq!(written().len(), 6);
    house.stop().await
}

/// A second stop would turn the slats by one step.
#[tokio::test]
async fn a_blind_is_stopped_once() -> TestResult {
    let house = House::start().await?;
    let id = "cover.kitchen_blind";
    let stops = || {
        let mut written = house.point.commands("Kitchen blind");
        written.retain(|(pairing, _)| *pairing == 33);
        written.len()
    };
    house.point.says("Kitchen blind", 288, "3")?;
    house.until_state(id, "closing").await?;
    let obeys = |obeys| house.point.behave(|manners| manners.obeys = obeys);
    // Two at once, and one more before it says that it stands still.
    obeys(crate::point::Obeys::Silently);
    house
        .point
        .behave(|manners| manners.slow_command = std::time::Duration::from_millis(50));
    let stop = || house.call("cover.stop_cover", id, Value::Null);
    let (one, two) = tokio::join!(stop(), stop());
    one?;
    two?;
    stop().await?;
    // It says where it is while it comes to a halt.
    house.point.says("Kitchen blind", 289, "75")?;
    house.until_has(id, "current_position", &json!(25)).await?;
    stop().await?;
    assert_eq!(stops(), 1);
    // It goes on all the same, and says so much later.
    tokio::time::sleep(std::time::Duration::from_millis(3200)).await;
    house.point.says("Kitchen blind", 289, "80")?;
    house.until_has(id, "current_position", &json!(20)).await?;
    stop().await?;
    assert_eq!(stops(), 2);
    house.point.says("Kitchen blind", 288, "1")?;
    house.until_state(id, "open").await?;
    // The connection ends after the access point has taken the stop.
    house.point.says("Kitchen blind", 288, "3")?;
    house.until_state(id, "closing").await?;
    obeys(crate::point::Obeys::HangsUpAfterwards);
    let _ = stop().await;
    house.until_state(id, "open").await?;
    assert_eq!(stops(), 3);
    // One that was refused can be tried again.
    house.point.says("Kitchen blind", 288, "3")?;
    house.until_state(id, "closing").await?;
    obeys(crate::point::Obeys::Not);
    house.refused("cover.stop_cover", id, Value::Null).await?;
    obeys(crate::point::Obeys::Aloud);
    stop().await?;
    assert_eq!(stops(), 5);
    house.stop().await
}

/// Somebody has it move again while the stop is still on its way.
#[tokio::test]
async fn a_blind_that_goes_on_after_a_stop_can_be_stopped() -> TestResult {
    let house = House::start().await?;
    let id = "cover.kitchen_blind";
    house.point.says("Kitchen blind", 288, "3")?;
    house.until_state(id, "closing").await?;
    house.point.behave(|manners| {
        manners.obeys = crate::point::Obeys::Silently;
        manners.slow_command = std::time::Duration::from_millis(200);
    });
    let written = || house.point.commands("Kitchen blind");
    let (stopped, opened) = tokio::join!(house.call("cover.stop_cover", id, Value::Null), async {
        house
            .until("the stop is there", || !written().is_empty())
            .await?;
        house.call("cover.open_cover", id, Value::Null).await
    });
    stopped?;
    opened?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    let expected = [(33, "0"), (32, "0"), (33, "0")];
    assert_eq!(
        written(),
        expected.map(|(at, value)| (at, value.to_owned()))
    );
    house.stop().await
}

/// The stop has not arrived at the blind. Whoever presses again after a while
/// means it.
#[tokio::test]
async fn a_stop_that_got_lost_can_be_repeated() -> TestResult {
    let house = House::start().await?;
    house
        .point
        .behave(|manners| manners.obeys = crate::point::Obeys::Silently);
    // One says that it moves, and nobody has heard anything of the other.
    house.point.says("Kitchen blind", 288, "3")?;
    house.until_state("cover.kitchen_blind", "closing").await?;
    house
        .call("cover.open_cover", "cover.bedroom_shutter", Value::Null)
        .await?;
    let ids = "cover.kitchen_blind, cover.bedroom_shutter";
    house.call("cover.stop_cover", ids, Value::Null).await?;
    tokio::time::sleep(std::time::Duration::from_millis(3200)).await;
    house.call("cover.stop_cover", ids, Value::Null).await?;
    for name in ["Kitchen blind", "Bedroom shutter"] {
        let mut written = house.point.commands(name);
        written.retain(|(pairing, _)| *pairing == 33);
        assert_eq!(written.len(), 2, "{name}");
    }
    house.stop().await
}

/// A blind that was not allowed to move stands still.
#[tokio::test]
async fn a_refused_move_is_no_move() -> TestResult {
    let house = House::start().await?;
    let id = "cover.kitchen_blind";
    let obeys = |obeys| house.point.behave(|manners| manners.obeys = obeys);
    let stop = || house.call("cover.stop_cover", id, Value::Null);
    let count = || house.point.commands("Kitchen blind").len();
    obeys(crate::point::Obeys::Not);
    house.refused("cover.open_cover", id, Value::Null).await?;
    obeys(crate::point::Obeys::Silently);
    stop().await?;
    assert_eq!(count(), 1);
    // It was on its way already, and that goes on.
    house.call("cover.open_cover", id, Value::Null).await?;
    obeys(crate::point::Obeys::Not);
    house.refused("cover.close_cover", id, Value::Null).await?;
    obeys(crate::point::Obeys::Silently);
    stop().await?;
    assert_eq!(count(), 4);
    // It was stopped a moment ago.
    house.point.says("Kitchen blind", 288, "3")?;
    house.until_state(id, "closing").await?;
    house.call("cover.open_cover", id, Value::Null).await?;
    stop().await?;
    obeys(crate::point::Obeys::Not);
    house.refused("cover.open_cover", id, Value::Null).await?;
    obeys(crate::point::Obeys::Silently);
    assert_eq!(count(), 7);
    stop().await?;
    assert_eq!(count(), 7);
    // Without an answer nobody knows, so it can be stopped.
    let id = "cover.bedroom_shutter";
    obeys(crate::point::Obeys::Never);
    house.refused("cover.open_cover", id, Value::Null).await?;
    obeys(crate::point::Obeys::Silently);
    house.call("cover.stop_cover", id, Value::Null).await?;
    assert_eq!(house.point.commands("Bedroom shutter").len(), 2);
    house.stop().await
}

/// The first of two is refused, and the blind moves for the second one.
#[tokio::test]
async fn a_refused_move_does_not_hide_the_next_one() -> TestResult {
    let house = House::start().await?;
    let id = "cover.kitchen_blind";
    house.point.behave(|manners| {
        manners.obeys = crate::point::Obeys::Not;
        manners.slow_command = std::time::Duration::from_millis(200);
    });
    let written = || house.point.commands("Kitchen blind");
    let (refused, closed) =
        tokio::join!(house.refused("cover.open_cover", id, Value::Null), async {
            house
                .until("the first is there", || !written().is_empty())
                .await?;
            house
                .point
                .behave(|manners| manners.obeys = crate::point::Obeys::Silently);
            house.call("cover.close_cover", id, Value::Null).await
        });
    refused?;
    closed?;
    house.call("cover.stop_cover", id, Value::Null).await?;
    assert_eq!(written().pop(), Some((33, "0".to_owned())));
    house.stop().await
}

/// A blind that was stopped and says that it does not move stands still, also if
/// it has never said that it moved.
#[tokio::test]
async fn a_blind_that_stands_after_a_stop_is_not_stopped_again() -> TestResult {
    let house = House::start().await?;
    house
        .point
        .behave(|manners| manners.obeys = crate::point::Obeys::Silently);
    for (id, name, pairing, value) in [
        ("cover.kitchen_blind", "Kitchen blind", 289, "31"),
        ("cover.bedroom_shutter", "Bedroom shutter", 288, "1"),
    ] {
        house.call("cover.open_cover", id, Value::Null).await?;
        house.call("cover.stop_cover", id, Value::Null).await?;
        house.point.says(name, pairing, value)?;
        house.until_heard().await?;
        house.call("cover.stop_cover", id, Value::Null).await?;
        assert_eq!(house.point.commands(name).len(), 2, "{name}");
    }
    house.stop().await
}

/// What was known before a move that was refused is known afterwards.
#[tokio::test]
async fn a_refused_move_changes_nothing_that_was_known() -> TestResult {
    let house = House::start().await?;
    let id = "cover.kitchen_blind";
    let obeys = |obeys| house.point.behave(|manners| manners.obeys = obeys);
    let count = || house.point.commands("Kitchen blind").len();
    let stop = || house.call("cover.stop_cover", id, Value::Null);
    // It has moved, somebody has asked in vain for the other way, and it is there.
    obeys(crate::point::Obeys::Silently);
    house.call("cover.open_cover", id, Value::Null).await?;
    house.point.says("Kitchen blind", 288, "2")?;
    house.until_state(id, "opening").await?;
    obeys(crate::point::Obeys::Not);
    house.refused("cover.close_cover", id, Value::Null).await?;
    house.point.says("Kitchen blind", 288, "1")?;
    house.until_state(id, "open").await?;
    obeys(crate::point::Obeys::Silently);
    stop().await?;
    assert_eq!(count(), 2);
    // Two at the same time, and both in vain.
    house.point.behave(|manners| {
        manners.obeys = crate::point::Obeys::Not;
        manners.slow_command = std::time::Duration::from_millis(200);
    });
    let (one, two) = tokio::join!(house.refused("cover.open_cover", id, Value::Null), async {
        house.until("the first is there", || count() == 3).await?;
        house.refused("cover.close_cover", id, Value::Null).await
    });
    one?;
    two?;
    obeys(crate::point::Obeys::Silently);
    stop().await?;
    assert_eq!(count(), 4);
    // An error says nothing about whether it moves.
    obeys(crate::point::Obeys::Error);
    house.refused("cover.open_cover", id, Value::Null).await?;
    obeys(crate::point::Obeys::Silently);
    stop().await?;
    assert_eq!(count(), 6);
    house.stop().await
}

/// The blind is faster than the answer to the stop.
#[tokio::test]
async fn a_blind_that_stands_before_the_stop_has_its_answer() -> TestResult {
    let house = House::start().await?;
    let id = "cover.kitchen_blind";
    let written = || house.point.commands("Kitchen blind");
    let stop = || house.call("cover.stop_cover", id, Value::Null);
    let silently = |slow| {
        house.point.behave(|manners| {
            manners.obeys = crate::point::Obeys::Silently;
            manners.slow_command = std::time::Duration::from_millis(slow);
        });
    };
    silently(0);
    house.call("cover.open_cover", id, Value::Null).await?;
    silently(500);
    let (stopped, stands) = tokio::join!(stop(), async {
        house
            .until("the stop is there", || written().len() == 2)
            .await?;
        house.point.says("Kitchen blind", 288, "1")?;
        house.until_heard().await
    });
    stopped?;
    stands?;
    silently(0);
    tokio::time::sleep(std::time::Duration::from_millis(3200)).await;
    stop().await?;
    assert_eq!(written().len(), 2);
    // Somebody at the wall has it move again before the answer is there.
    house.point.says("Kitchen blind", 288, "3")?;
    house.until_state(id, "closing").await?;
    silently(500);
    let (stopped, moves) = tokio::join!(stop(), async {
        house
            .until("the stop is there", || written().len() == 3)
            .await?;
        house.point.says("Kitchen blind", 288, "1")?;
        house.until_state(id, "open").await?;
        house.point.says("Kitchen blind", 288, "3")?;
        house.until_state(id, "closing").await
    });
    stopped?;
    moves?;
    silently(0);
    stop().await?;
    assert_eq!(written().len(), 4);
    house.stop().await
}

/// The blind was on its way and is stopped, and a move before that is refused.
#[tokio::test]
async fn a_refused_move_does_not_undo_a_stop() -> TestResult {
    let house = House::start().await?;
    let id = "cover.kitchen_blind";
    let written = || house.point.commands("Kitchen blind");
    let stop = || house.call("cover.stop_cover", id, Value::Null);
    house.point.says("Kitchen blind", 288, "3")?;
    house.until_state(id, "closing").await?;
    house.point.behave(|manners| {
        manners.obeys = crate::point::Obeys::Not;
        manners.slow_command = std::time::Duration::from_millis(200);
    });
    let (refused, stopped) =
        tokio::join!(house.refused("cover.open_cover", id, Value::Null), async {
            house
                .until("the move is there", || !written().is_empty())
                .await?;
            house
                .point
                .behave(|manners| manners.obeys = crate::point::Obeys::Silently);
            stop().await
        });
    refused?;
    stopped?;
    stop().await?;
    let expected = [(32, "0"), (33, "0")];
    assert_eq!(
        written(),
        expected.map(|(at, value)| (at, value.to_owned()))
    );
    house.stop().await
}

/// Nobody knows whether the blind moves if the answer cannot be read.
#[tokio::test]
async fn a_blind_can_be_stopped_after_an_answer_that_says_nothing() -> TestResult {
    use crate::point::Obeys;
    let house = House::start().await?;
    for (id, name, obeys) in [
        ("cover.kitchen_blind", "Kitchen blind", Obeys::Unreadably),
        (
            "cover.bedroom_shutter",
            "Bedroom shutter",
            Obeys::WithoutResult,
        ),
    ] {
        house.point.behave(|manners| manners.obeys = obeys);
        house.refused("cover.open_cover", id, Value::Null).await?;
        house
            .point
            .behave(|manners| manners.obeys = Obeys::Silently);
        house.call("cover.stop_cover", id, Value::Null).await?;
        assert_eq!(house.point.commands(name).len(), 2, "{name}");
    }
    house.stop().await
}
