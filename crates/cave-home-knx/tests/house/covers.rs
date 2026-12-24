// SPDX-License-Identifier: Apache-2.0
//! Blinds in the home: with a position they tell, and with one that is worked
//! out from the time they take.

use crate::hub::{Changes, Hub};
use crate::interface::{HUB, Interface};
use crate::support::{TestError, TestResult};
use cave_home_knx::Payload;
use cave_home_knx::knxip::{Status, Transport};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const UP: Payload = Payload::Small(0);
const DOWN: Payload = Payload::Small(1);

fn byte(value: u8) -> Payload {
    Payload::Bytes(vec![value])
}

async fn command(interface: &Interface, address: &str, value: Payload) -> TestResult {
    let expected = (address.to_owned(), value);
    let heard = interface.command().await?;
    if heard == expected {
        Ok(())
    } else {
        Err(format!("{heard:?} instead of {expected:?}").into())
    }
}

/// A blind that goes to positions and tells them.
#[tokio::test]
async fn a_blind_with_positions() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.knows("3/2/1", byte(0))?;
    let text = "
cover:
  name: Office
  move_long_address: 3/0/1
  move_short_address: 3/1/1
  stop_address: 3/4/1
  position_address: 3/3/1
  position_state_address: 3/2/1
  angle_address: 3/5/1
  angle_state_address: 3/6/1
  travelling_time_down: 1000
  travelling_time_up: 1000
";
    let hub = Hub::start(&interface, text).await?;
    hub.until_it_is("cover.office", "open").await?;
    interface.says("3/6/1", byte(51))?;
    hub.until_it_has("cover.office", "current_tilt_position", json!(80))
        .await?;
    assert_eq!(
        hub.attributes("cover.office"),
        json!({
            "device_class": "blind",
            "supported_features": 255,
            "is_closed": false,
            "current_position": 100,
            "current_tilt_position": 80,
            "open_tilt_position": 100,
            "closed_tilt_positions": [0],
        })
    );
    let id = hub
        .home
        .entities()
        .get("cover.office")
        .map(|entity| entity.unique_id);
    assert_eq!(id.as_deref(), Some("3/0/1_3/3/1"));

    hub.call("cover.close_cover", "cover.office", json!({}))
        .await?;
    command(&interface, "3/0/1", DOWN).await?;
    hub.until_it_is("cover.office", "closing").await?;
    interface.says("3/2/1", byte(255))?;
    hub.until_it_is("cover.office", "closed").await?;
    assert_eq!(hub.attributes("cover.office")["is_closed"], true);

    let half = json!({ "position": 40 });
    hub.call("cover.set_cover_position", "cover.office", half)
        .await?;
    command(&interface, "3/3/1", byte(153)).await?;
    hub.until_it_is("cover.office", "opening").await?;
    interface.says("3/2/1", byte(153))?;
    hub.until_it_is("cover.office", "open").await?;
    assert_eq!(hub.attributes("cover.office")["current_position"], 40);

    // It is stopped on its way, and says where it is.
    hub.call("cover.open_cover", "cover.office", json!({}))
        .await?;
    command(&interface, "3/0/1", UP).await?;
    hub.until_it_is("cover.office", "opening").await?;
    hub.call("cover.stop_cover", "cover.office", json!({}))
        .await?;
    command(&interface, "3/4/1", DOWN).await?;
    hub.until_it_is("cover.office", "open").await?;

    let tilt = json!({ "tilt_position": 100 });
    hub.call("cover.set_cover_tilt_position", "cover.office", tilt)
        .await?;
    command(&interface, "3/5/1", byte(0)).await?;
    hub.call("cover.close_cover_tilt", "cover.office", json!({}))
        .await?;
    command(&interface, "3/5/1", byte(255)).await?;
    hub.stop().await?;
    assert_eq!(interface.mistakes(), [""; 0]);
    Ok(())
}

/// A shutter that knows up, down and one step, and takes 200 milliseconds.
async fn shutter(more: &str) -> Result<(Interface, Hub), TestError> {
    let interface = Interface::start(Transport::Udp).await?;
    let text = format!(
        "cover:\n  name: Shutter\n  move_long_address: 3/0/1\n  move_short_address: 3/1/1\n  \
         device_class: shutter\n{more}"
    );
    let hub = Hub::start(&interface, &text).await?;
    assert_eq!(hub.state("cover.shutter").as_deref(), Some("unknown"));
    Ok((interface, hub))
}

const QUICK: &str = "  travelling_time_down: 0.2\n  travelling_time_up: 0.2\n";

/// It tells nothing, so its position is worked out from the time.
#[tokio::test]
async fn a_shutter_without_positions() -> TestResult {
    let (interface, hub) = shutter(QUICK).await?;
    let attributes = hub.attributes("cover.shutter");
    assert_eq!(attributes["device_class"], "shutter");
    assert_eq!(
        attributes["supported_features"],
        1 | 2 | 4 | 8 | 16 | 32 | 64
    );
    // It has slats, and nobody can tell how far they are open.
    for name in ["open_tilt_position", "closed_tilt_positions"] {
        assert_eq!(attributes[name], Value::Null, "{name}");
    }
    // Nobody knows where it is: only an end can be reached.
    let half = json!({ "position": 50 });
    let refusal = hub.refusal("cover.set_cover_position", "cover.shutter", half.clone());
    let refusal = refusal.await?;
    assert!(
        refusal.ends_with(
            "cover.shutter: nobody knows yet where it is; open or close it once to its end"
        ),
        "{refusal}"
    );
    let up = json!({ "position": 100 });
    hub.call("cover.set_cover_position", "cover.shutter", up)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    hub.until_it_is("cover.shutter", "open").await?;

    // The slats and the shutter have one motor.
    hub.call("cover.stop_cover_tilt", "cover.shutter", json!({}))
        .await?;
    command(&interface, "3/1/1", UP).await?;

    let mut changes = Changes::of(&hub.home, "cover.shutter");
    // Somebody at the wall.
    interface.says("3/0/1", DOWN)?;
    hub.until_it_is("cover.shutter", "closed").await?;
    assert_eq!(changes.so_far(), ["closing", "closed"]);

    // Half way, and then the hub stops it.
    let begin = Instant::now();
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    assert!(begin.elapsed() >= Duration::from_millis(100));
    hub.until_it_is("cover.shutter", "open").await?;
    let position = hub.attributes("cover.shutter")["current_position"].clone();
    assert!(
        position.as_u64().is_some_and(|at| (45..=100).contains(&at)),
        "{position}"
    );
    hub.stop().await
}

/// Another telegram in between: the hub does not stop what somebody else has
/// begun.
#[tokio::test]
async fn somebody_at_the_wall_comes_first() -> TestResult {
    let slow = "  travelling_time_down: 1.0\n  travelling_time_up: 1.0\n";
    let (interface, hub) = shutter(slow).await?;
    hub.call("cover.close_cover", "cover.shutter", json!({}))
        .await?;
    command(&interface, "3/0/1", DOWN).await?;
    hub.until_it_is("cover.shutter", "closed").await?;
    // The other way, and on in the same way.
    for (pressed, end) in [(DOWN, "closed"), (UP, "open")] {
        let half = json!({ "position": 50 });
        hub.call("cover.set_cover_position", "cover.shutter", half)
            .await?;
        command(&interface, "3/0/1", UP).await?;
        interface.says("3/0/1", pressed)?;
        let position = if end == "open" { 100 } else { 0 };
        hub.until(end, |hub| {
            let is_there = hub.attributes("cover.shutter")["current_position"] == position;
            is_there && hub.state("cover.shutter").as_deref() == Some(end)
        })
        .await?;
    }
    // Somebody stops it before it is there.
    let half = json!({ "position": 50 });
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "3/0/1", DOWN).await?;
    interface.says("3/1/1", DOWN)?;
    hub.until_it_is("cover.shutter", "open").await?;
    tokio::time::sleep(Duration::from_millis(600)).await;
    // The next thing the hub says is what it is asked for now, and no stop.
    hub.call("cover.close_cover", "cover.shutter", json!({}))
        .await?;
    command(&interface, "3/0/1", DOWN).await?;
    hub.stop().await
}

/// Somebody presses a button while the command is still on its way. It comes
/// after that, so the blind does what the hub wants, and is stopped.
#[tokio::test]
async fn a_button_before_the_command_is_through() -> TestResult {
    let slow = "  travelling_time_down: 1.0\n  travelling_time_up: 1.0\n";
    let (interface, hub) = shutter(slow).await?;
    interface.says("3/0/1", DOWN)?;
    hub.until_it_is("cover.shutter", "closed").await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(200));
    let half = json!({ "position": 50 });
    let button = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        interface.says("3/0/1", DOWN)
    };
    let command_to_go = hub.call("cover.set_cover_position", "cover.shutter", half);
    let (gone, pressed) = tokio::join!(command_to_go, button);
    gone?;
    pressed?;
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    hub.stop().await
}

#[tokio::test]
async fn toggle_stops_and_turns_round() -> TestResult {
    let long = "  travelling_time_down: 0.2\n  travelling_time_up: 100\n  invert_updown: true\n";
    let (interface, hub) = shutter(long).await?;
    let toggle = || hub.call("cover.toggle", "cover.shutter", json!({}));
    hub.call("cover.close_cover", "cover.shutter", json!({}))
        .await?;
    // The other way round.
    command(&interface, "3/0/1", UP).await?;
    hub.until_it_is("cover.shutter", "closed").await?;
    toggle().await?;
    command(&interface, "3/0/1", DOWN).await?;
    hub.until_it_is("cover.shutter", "opening").await?;
    toggle().await?;
    // The step that stops it goes the way it was going.
    command(&interface, "3/1/1", DOWN).await?;
    hub.until("the stop", |hub| {
        !matches!(
            hub.state("cover.shutter").as_deref(),
            Some("opening" | "closing")
        )
    })
    .await?;
    hub.call("homeassistant.toggle", "cover.shutter", json!({}))
        .await?;
    command(&interface, "3/0/1", UP).await?;
    hub.stop().await
}

#[tokio::test]
async fn calls_that_are_none() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "cover: {name: Awning, position_address: 3/3/1, invert_position: true}";
    let hub = Hub::start(&interface, text).await?;
    for (service, data, why) in [
        ("cover.set_cover_position", json!({}), "needs a `position`"),
        (
            "cover.set_cover_position",
            json!({ "position": 101 }),
            "takes 0 to 100 for `position`",
        ),
        (
            "cover.set_cover_position",
            json!({ "position": "half" }),
            "takes a whole number for `position`",
        ),
        (
            "cover.open_cover",
            json!({ "brightness": 1 }),
            "does not take `brightness`",
        ),
        ("cover.stop_cover", json!({}), "cannot do that"),
        ("cover.stop_cover_tilt", json!({}), "cannot do that"),
        ("cover.open_cover_tilt", json!({}), "cannot do that"),
    ] {
        let refusal = hub.refusal(service, "cover.awning", data).await?;
        assert!(refusal.contains(why), "{service}: {refusal}");
    }
    // Without up and down it goes to its ends by position.
    hub.call("cover.open_cover", "all", json!({})).await?;
    command(&interface, "3/3/1", byte(255)).await?;
    hub.until_it_is("cover.awning", "open").await?;
    // Nobody is meant, or somebody who is not there.
    hub.call("cover.close_cover", "cover.nobody", json!({}))
        .await?;
    let position = json!({ "position": "25" });
    hub.call("cover.set_cover_position", "cover.awning", position)
        .await?;
    command(&interface, "3/3/1", byte(64)).await?;
    // Without the bus nobody is asked, and nothing waits for later.
    interface.behaves(|conduct| conduct.refuses = Some(Status::NoMoreConnections));
    interface.hangs_up();
    hub.until_it_is("cover.awning", "unavailable").await?;
    hub.call("cover.open_cover", "cover.awning", json!({}))
        .await?;
    interface.behaves(|conduct| conduct.refuses = None);
    // It has gone on to its place without the bus.
    hub.until_it_is("cover.awning", "closing").await?;
    hub.call("cover.close_cover", "cover.awning", json!({}))
        .await?;
    command(&interface, "3/3/1", byte(0)).await?;
    hub.stop().await
}

/// Slats without a group that stops them do not say that they can be stopped.
#[tokio::test]
async fn slats_that_cannot_be_stopped() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "cover: {name: Slats, position_address: 3/3/1, angle_address: 3/5/1}";
    let hub = Hub::start(&interface, text).await?;
    let features = hub.attributes("cover.slats")["supported_features"].clone();
    assert_eq!(features, 1 | 2 | 4 | 128);
    hub.stop().await
}

const SECOND: &str = "  travelling_time_down: 1.0\n  travelling_time_up: 1.0\n";

/// A shutter that is closed, and takes a second from one end to the other.
async fn closed(more: &str) -> Result<(Interface, Hub), TestError> {
    let (interface, hub) = shutter(&format!("{SECOND}{more}")).await?;
    interface.says("3/0/1", DOWN)?;
    hub.until_it_is("cover.shutter", "closed").await?;
    Ok((interface, hub))
}

/// Two people, or a finger on a slider: the last place counts.
#[tokio::test]
async fn many_positions_at_once() -> TestResult {
    let (interface, hub) = closed("").await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(20));
    let to = |position: u8| {
        let data = json!({ "position": position });
        hub.call("cover.set_cover_position", "cover.shutter", data)
    };
    let (first, second, third) = tokio::join!(to(30), to(40), to(50));
    first.and(second).and(third)?;
    // However many commands to go up there are, there is a stop behind them.
    while interface.command().await? != ("3/1/1".to_owned(), UP) {}
    hub.until_it_is("cover.shutter", "open").await?;
    let position = hub.attributes("cover.shutter")["current_position"].as_u64();
    assert!(
        position.is_some_and(|at| (45..=60).contains(&at)),
        "{position:?}"
    );
    hub.stop().await
}

/// It is asked to stop where it is at the moment.
#[tokio::test]
async fn a_stop_that_gets_lost_is_said_again() -> TestResult {
    let (interface, hub) = closed("").await?;
    interface.behaves(|conduct| {
        conduct.refuses_group.insert("3/1/1".to_owned(), 2);
    });
    let half = json!({ "position": 50 });
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    hub.stop().await
}

/// With a group for the position it is asked where it is when it should be there:
/// something may be in its way.
#[tokio::test]
async fn a_blind_that_does_not_move() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    interface.knows("3/2/1", byte(0))?;
    let text = "cover: {name: Shutter, move_long_address: 3/0/1, move_short_address: 3/1/1, \
                position_state_address: 3/2/1, travelling_time_down: 0.1}";
    let hub = Hub::start(&interface, text).await?;
    hub.until_it_is("cover.shutter", "open").await?;
    interface.questions();
    let mut changes = Changes::of(&hub.home, "cover.shutter");
    hub.call("cover.close_cover", "cover.shutter", json!({}))
        .await?;
    interface.question("3/2/1").await?;
    hub.until_it_is("cover.shutter", "open").await?;
    let changes = changes.so_far();
    assert_eq!(
        changes.last().map(String::as_str),
        Some("open"),
        "{changes:?}"
    );
    hub.stop().await
}

/// A command that did not come through is not waited for.
#[tokio::test]
async fn a_command_that_gets_lost() -> TestResult {
    let (interface, hub) = closed("").await?;
    interface.behaves(|conduct| {
        conduct.refuses_group.insert("3/0/1".to_owned(), 1);
    });
    let half = json!({ "position": 50 });
    hub.refusal("cover.set_cover_position", "cover.shutter", half.clone())
        .await?;
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    hub.stop().await
}

/// Whoever wanted it to move has gone before that was said.
#[tokio::test]
async fn a_command_that_nobody_waits_for() -> TestResult {
    let more = "light: {name: Lamp, address: 1/0/1}\n";
    let (interface, hub) = closed(more).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(200));
    let half = json!({ "position": 50 });
    let position = hub.call("cover.set_cover_position", "cover.shutter", half.clone());
    let impatient = tokio::time::timeout(Duration::from_millis(50), position);
    let lamp = hub.call("light.turn_on", "light.lamp", json!({}));
    let (lamp, impatient) = tokio::join!(lamp, impatient);
    lamp?;
    assert!(impatient.is_err());
    interface.behaves(|conduct| conduct.is_slow = Duration::ZERO);
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "1/0/1", DOWN).await?;
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    hub.stop().await
}

/// The interface says so late that a command was on the bus. The call has failed,
/// and the blind moves, so it is stopped where somebody wanted it.
#[tokio::test]
async fn a_command_that_comes_through_late() -> TestResult {
    let (interface, hub) = closed("").await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(3200));
    let half = json!({ "position": 50 });
    hub.refusal("cover.set_cover_position", "cover.shutter", half)
        .await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::ZERO);
    command(&interface, "3/0/1", UP).await?;
    hub.until_it_is("cover.shutter", "opening").await?;
    command(&interface, "3/1/1", UP).await?;
    hub.stop().await
}

/// A place somebody wanted it at before is nothing to a command for all blinds.
#[tokio::test]
async fn all_blinds_close_after_one_was_half_open() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "cover:\n  - {name: Shutter, move_long_address: [3/0/1, 3/0/0], move_short_address: \
                3/1/1, travelling_time_down: 0.2, travelling_time_up: 0.2}\n  - {name: All, \
                move_long_address: 3/0/0}";
    let hub = Hub::start(&interface, text).await?;
    interface.says("3/0/1", DOWN)?;
    hub.until_it_is("cover.shutter", "closed").await?;
    let half = json!({ "position": 50 });
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    hub.until_it_is("cover.shutter", "open").await?;
    hub.call("cover.close_cover", "cover.all", json!({}))
        .await?;
    command(&interface, "3/0/0", DOWN).await?;
    hub.until_it_is("cover.shutter", "closed").await?;
    assert_eq!(hub.attributes("cover.shutter")["current_position"], 0);
    // The next thing the hub says is no stop.
    hub.call("cover.open_cover", "cover.shutter", json!({}))
        .await?;
    command(&interface, "3/0/1", UP).await?;
    hub.stop().await
}

/// A finger on a slider, while something else is on its way to the bus.
#[tokio::test]
async fn the_last_of_many_places_counts() -> TestResult {
    let (interface, hub) = closed("light: {name: Lamp, address: 1/0/1}\n").await?;
    let to = |position: u8| {
        let data = json!({ "position": position });
        hub.call("cover.set_cover_position", "cover.shutter", data)
    };
    to(40).await?;
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    hub.until_it_is("cover.shutter", "open").await?;
    let at = hub.attributes("cover.shutter")["current_position"].as_u64();
    let at = u8::try_from(at.ok_or("no position")?)?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(50));
    let lamp = hub.call("light.turn_on", "light.lamp", json!({}));
    let all = tokio::join!(lamp, to(60), to(70), to(99), to(at));
    all.0.and(all.1).and(all.2).and(all.3).and(all.4)?;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let position = hub.attributes("cover.shutter")["current_position"].as_u64();
    assert!(position.is_some_and(|at| at < 60), "{position:?}");
    hub.stop().await
}

/// The hub is about to stop one blind when all are closed. What stops the one way
/// would stop the other as well.
#[tokio::test]
async fn no_stop_behind_a_command_for_all_blinds() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = "cover:\n  - {name: Shutter, move_long_address: [3/0/1, 3/0/0], move_short_address: \
                3/1/1, travelling_time_down: 1, travelling_time_up: 1}\n  - {name: All, \
                move_long_address: 3/0/0}";
    let hub = Hub::start(&interface, text).await?;
    interface.says("3/0/1", DOWN)?;
    hub.until_it_is("cover.shutter", "closed").await?;
    let half = json!({ "position": 50 });
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    tokio::time::sleep(Duration::from_millis(350)).await;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(400));
    hub.call("cover.close_cover", "cover.all", json!({}))
        .await?;
    command(&interface, "3/0/0", DOWN).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::ZERO);
    hub.until_it_is("cover.shutter", "closed").await?;
    hub.call("cover.open_cover", "cover.shutter", json!({}))
        .await?;
    command(&interface, "3/0/1", UP).await?;
    hub.stop().await
}

/// Another program on the bus has the address of the hub, as every hub with
/// routing has the same one. What it says is nothing the hub has wanted.
#[tokio::test]
async fn somebody_with_the_same_address() -> TestResult {
    let (interface, hub) = closed("").await?;
    let half = json!({ "position": 50 });
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    interface.says_as(HUB, "3/0/1", UP)?;
    hub.until_it_has("cover.shutter", "current_position", json!(100))
        .await?;
    hub.stop().await
}

/// Nobody is there to stop it later.
#[tokio::test]
async fn the_hub_stops_a_blind_before_it_ends() -> TestResult {
    let (interface, mut hub) = closed("light: {name: Lamp, address: 1/0/1}\n").await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(100));
    let half = json!({ "position": 50 });
    let knx = hub.knx.take().ok_or("no adapter")?;
    let call = hub.call("cover.set_cover_position", "cover.shutter", half);
    // This one waits, and is nothing that has to be said at the end.
    let lamp = hub.call("light.turn_on", "light.lamp", json!({}));
    let end = async {
        // The command to go up is on its way.
        tokio::time::sleep(Duration::from_millis(50)).await;
        knx.stop().await;
    };
    let (_, _, ()) = tokio::join!(call, lamp, end);
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    interface.is_free().await?;
    assert_eq!(interface.mistakes(), [""; 0]);
    hub.stop().await
}

/// Sixty lamps, which can be switched all at once.
fn lamps() -> String {
    let lamps = (1..=60).map(|lamp| format!("  - {{name: Lamp {lamp}, address: 1/0/{lamp}}}\n"));
    format!("light:\n{}", lamps.collect::<String>())
}

/// The next thing the hub says that is not to one of them.
async fn beside_the_lamps(interface: &Interface) -> Result<(String, Payload), TestError> {
    loop {
        let command = interface.command().await?;
        if !command.0.starts_with("1/0/") {
            return Ok(command);
        }
    }
}

/// What the hub has to say by itself does not wait behind what others want.
#[tokio::test]
async fn a_stop_comes_before_the_lamps() -> TestResult {
    let (interface, hub) = closed(&lamps()).await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(20));
    let half = json!({ "position": 50 });
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    hub.call("light.turn_on", "all", json!({})).await?;
    let mut before = 0;
    while interface.command().await? != ("3/1/1".to_owned(), UP) {
        before += 1;
    }
    // It was due after half a second, and all of them take more than a second.
    assert!(before < 60, "{before} lamps came first");
    hub.stop().await
}

/// A place was ahead when somebody wanted it. By the time the command goes out it is
/// behind.
#[tokio::test]
async fn a_place_it_passes_while_the_command_waits() -> TestResult {
    let slow = "  travelling_time_down: 0.2\n  travelling_time_up: 1.5\n";
    let (interface, hub) = shutter(&format!("{slow}{}", lamps())).await?;
    interface.says("3/0/1", DOWN)?;
    hub.until_it_is("cover.shutter", "closed").await?;
    interface.behaves(|conduct| conduct.is_slow = Duration::from_millis(20));
    hub.call("cover.open_cover", "cover.shutter", json!({}))
        .await?;
    command(&interface, "3/0/1", UP).await?;
    let place = json!({ "position": 40 });
    let (lamps, place) = tokio::join!(
        hub.call("light.turn_on", "all", json!({})),
        hub.call("cover.set_cover_position", "cover.shutter", place)
    );
    lamps.and(place)?;
    for expected in [("3/0/1", DOWN), ("3/1/1", DOWN)] {
        let (address, value) = beside_the_lamps(&interface).await?;
        assert_eq!((address.as_str(), value), expected);
    }
    hub.stop().await
}

/// Somebody wants it to stay where it just is, and the stop gets lost.
#[tokio::test]
async fn a_blind_that_shall_stay_where_it_is() -> TestResult {
    let slow = "  travelling_time_down: 0.2\n  travelling_time_up: 200\n";
    let (interface, hub) = shutter(slow).await?;
    interface.says("3/0/1", DOWN)?;
    hub.until_it_is("cover.shutter", "closed").await?;
    let far = json!({ "position": 90 });
    hub.call("cover.set_cover_position", "cover.shutter", far)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    let at = |hub: &Hub| hub.attributes("cover.shutter")["current_position"].as_u64();
    hub.until("it has gone a little", |hub| {
        at(hub).is_some_and(|at| at > 0)
    })
    .await?;
    interface.behaves(|conduct| {
        conduct.refuses_group.insert("3/1/1".to_owned(), 2);
    });
    let place = at(&hub);
    let here = json!({ "position": place });
    // Whoever wants that hears how it has ended.
    hub.call("cover.set_cover_position", "cover.shutter", here)
        .await?;
    command(&interface, "3/1/1", UP).await?;
    hub.until_it_is("cover.shutter", "open").await?;
    assert_eq!(at(&hub), place);
    hub.stop().await
}

/// It goes on while the connection is gone. As soon as there is a way to say so it
/// comes to its place.
#[tokio::test]
async fn a_blind_on_its_way_when_the_connection_ends() -> TestResult {
    let slow = "  travelling_time_down: 0.2\n  travelling_time_up: 3\n";
    let (interface, hub) = shutter(slow).await?;
    interface.says("3/0/1", DOWN)?;
    hub.until_it_is("cover.shutter", "closed").await?;
    let half = json!({ "position": 50 });
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    interface.hangs_up();
    interface.opened(2).await?;
    hub.until_it_is("cover.shutter", "opening").await?;
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    hub.until_it_is("cover.shutter", "open").await?;
    assert_eq!(hub.attributes("cover.shutter")["current_position"], 50);
    hub.stop().await
}

/// A break of the connection takes nothing away. The home says that nobody has told
/// it since then, and still finds a place from there.
#[tokio::test]
async fn a_blind_is_where_it_was_after_a_break() -> TestResult {
    let interface = Interface::start(Transport::Udp).await?;
    let text = format!(
        "cover:\n  - {{name: Shutter, move_long_address: 3/0/1, move_short_address: 3/1/1, \
         {time}}}\n  - {{name: Blind, move_long_address: 3/0/2, move_short_address: 3/1/2, \
         position_state_address: 3/2/2, angle_address: 3/5/2, {time}}}\n",
        time = "travelling_time_down: 0.2, travelling_time_up: 3"
    );
    let hub = Hub::start(&interface, &text).await?;
    let told = |hub: &Hub, id: &str, name: &str| hub.attributes(id)[name].clone();
    // Nobody has said anything yet.
    assert_eq!(told(&hub, "cover.shutter", "assumed_state"), true);
    interface.says("3/0/1", DOWN)?;
    interface.says("3/2/2", byte(102))?;
    interface.says("3/5/2", byte(51))?;
    for (id, state) in [("cover.shutter", "closed"), ("cover.blind", "open")] {
        hub.until_it_is(id, state).await?;
        assert_eq!(told(&hub, id, "assumed_state"), Value::Null, "{id}");
    }
    hub.until_it_has("cover.blind", "current_tilt_position", json!(80))
        .await?;

    interface.hangs_up();
    hub.until_it_is("cover.shutter", "unavailable").await?;
    for (id, state, position) in [("cover.shutter", "closed", 0), ("cover.blind", "open", 60)] {
        hub.until_it_is(id, state).await?;
        assert_eq!(told(&hub, id, "current_position"), position);
        assert_eq!(told(&hub, id, "assumed_state"), true);
    }
    assert_eq!(told(&hub, "cover.blind", "current_tilt_position"), 80);
    // It tells the same as before: then that is so.
    interface.says("3/2/2", byte(102))?;
    hub.until_it_has("cover.blind", "assumed_state", Value::Null)
        .await?;
    let half = json!({ "position": 50 });
    hub.call("cover.set_cover_position", "cover.shutter", half)
        .await?;
    command(&interface, "3/0/1", UP).await?;
    command(&interface, "3/1/1", UP).await?;
    hub.until_it_is("cover.shutter", "open").await?;
    assert_eq!(told(&hub, "cover.shutter", "current_position"), 50);
    assert_eq!(told(&hub, "cover.shutter", "assumed_state"), Value::Null);
    hub.stop().await
}

/// A panel at the wall asks which way the shutter went last. That moves nothing.
#[tokio::test]
async fn an_answer_is_no_command() -> TestResult {
    let (interface, hub) = closed("light: {name: Lamp, address: 1/0/1}\n").await?;
    let mut changes = Changes::of(&hub.home, "cover.shutter");
    interface.answers("3/0/1", UP)?;
    interface.answers("3/1/1", UP)?;
    interface.says("1/0/1", DOWN)?;
    hub.until_it_is("light.lamp", "on").await?;
    assert_eq!(changes.so_far(), [""; 0]);
    assert_eq!(hub.state("cover.shutter").as_deref(), Some("closed"));
    hub.stop().await
}
