// SPDX-License-Identifier: Apache-2.0
//! The services of `cover` (`components/cover/__init__.py` of Home Assistant
//! 2026.5.2).

use crate::support::{Scratch, TestError, TestResult, attributes, entity, notes};
use cave_home_hub::command::{Command, Cover, Percent};
use cave_home_hub::feature::cover::{
    CLOSE, CLOSE_TILT, OPEN, OPEN_TILT, SET_POSITION, SET_TILT_POSITION, SPEED, STOP, STOP_TILT,
};
use cave_home_hub::{Attributes, HassError, Home};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

/// The entity id of the cover in these tests.
const BLIND: &str = "cover.blind";

/// Add the cover to `home`. Returns what it is asked for.
fn blind(home: &Home) -> Result<UnboundedReceiver<Command>, TestError> {
    let (control, asked) = notes();
    let id = home.add_entity(entity("cover", "1", "Blind"), control)?;
    assert_eq!(id, BLIND);
    Ok(asked)
}

/// The cover says that it is `state`, with these other things if they are
/// there: what it can do, how far open it is, and its slats.
fn say(
    home: &Home,
    state: &str,
    can: Option<u32>,
    open: Option<u8>,
    tilt: Option<u8>,
) -> TestResult {
    let said = attributes([
        ("supported_features", json!(can)),
        ("current_position", json!(open)),
        ("current_tilt_position", json!(tilt)),
    ]);
    home.report(BLIND, state, said)?;
    Ok(())
}

/// Call `cover.<service>` with `data` for the cover.
async fn call(home: &Home, service: &str, mut data: Value) -> Result<(), HassError> {
    data["entity_id"] = json!(BLIND);
    let services = home.services();
    let answer = services.call("cover", service, Some(data), None, false);
    answer.await.map(drop)
}

/// The one thing `asked` has been asked for.
fn one(asked: &mut UnboundedReceiver<Command>) -> Result<Cover, TestError> {
    let command = asked.try_recv()?;
    assert!(asked.is_empty(), "there is more");
    match command {
        Command::Cover(command) => Ok(command),
        other => Err(format!("{other:?} is for no cover").into()),
    }
}

fn percent(value: u8) -> Result<Percent, TestError> {
    Percent::new(value).ok_or_else(|| "too much".into())
}

#[tokio::test]
async fn a_cover_opens_closes_stops_and_moves_to_a_position() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = blind(&home)?;
    let can = OPEN | CLOSE | STOP | SET_POSITION;
    let can = can | OPEN_TILT | CLOSE_TILT | STOP_TILT | SET_TILT_POSITION;
    say(&home, "open", Some(can), None, None)?;
    let to = |position: Value| json!({ "position": position });
    let slats_to = |position: Value| json!({ "tilt_position": position });
    for (service, data, expected) in [
        ("open_cover", json!({}), Cover::Open),
        ("close_cover", json!({}), Cover::Close),
        ("stop_cover", json!({}), Cover::Stop),
        (
            "set_cover_position",
            to(json!(0)),
            Cover::Position(percent(0)?),
        ),
        (
            "set_cover_position",
            to(json!(100)),
            Cover::Position(percent(100)?),
        ),
        (
            "set_cover_position",
            to(json!("40")),
            Cover::Position(percent(40)?),
        ),
        // What is behind the point is left out first.
        (
            "set_cover_position",
            to(json!(40.9)),
            Cover::Position(percent(40)?),
        ),
        (
            "set_cover_position",
            to(json!(100.9)),
            Cover::Position(percent(100)?),
        ),
        (
            "set_cover_position",
            to(json!(-0.9)),
            Cover::Position(percent(0)?),
        ),
        ("open_cover_tilt", json!({}), Cover::OpenTilt),
        ("close_cover_tilt", json!({}), Cover::CloseTilt),
        ("stop_cover_tilt", json!({}), Cover::StopTilt),
        (
            "set_cover_tilt_position",
            slats_to(json!(7)),
            Cover::TiltPosition(percent(7)?),
        ),
    ] {
        call(&home, service, data.clone()).await?;
        assert_eq!(one(&mut asked)?, expected, "{service} {data}");
    }
    // The state is still what the cover has said.
    assert!(home.states().is_state(BLIND, "open"));

    for (service, data, why) in [
        ("set_cover_position", json!({}), "needs a `position`"),
        (
            "set_cover_position",
            to(json!(101)),
            "0 to 100 for `position`",
        ),
        (
            "set_cover_position",
            to(json!(-1)),
            "0 to 100 for `position`",
        ),
        ("set_cover_position", to(json!("half")), "a whole number"),
        (
            "set_cover_position",
            slats_to(json!(5)),
            "does not take `tilt_position`",
        ),
        ("set_cover_tilt_position", slats_to(json!(101)), "0 to 100"),
        ("open_cover", to(json!(50)), "does not take `position`"),
    ] {
        let refused = call(&home, service, data.clone()).await;
        let Err(HassError::ServiceValidationError(message)) = refused else {
            return Err(format!("{service} {data}: {refused:?}").into());
        };
        assert!(message.contains(why), "{service} {data}: {message}");
        assert!(asked.is_empty(), "{service} {data}");
    }
    Ok(())
}

/// `CoverEntity._get_toggle_function`.
/// The shutter of the bedroom goes up slowly in the morning, because that is
/// quiet. Of a speed that a cover does not have it is not told
/// (`CoverEntity._without_unsupported_speed`, release 2026.12.3).
#[tokio::test]
async fn a_cover_moves_at_one_of_its_speeds() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = blind(&home)?;
    let has = |speeds: &[&str]| {
        let can = json!(OPEN | CLOSE | STOP | SET_POSITION | SPEED);
        let speeds = json!(speeds);
        attributes([("supported_features", can), ("supported_speeds", speeds)])
    };
    home.report(BLIND, "open", has(&["slow", "fast"]))?;
    let at = |speed: &str, to: Cover| Command::CoverAtSpeed(to, speed.to_owned());
    let half = Cover::Position(percent(50)?);
    for (service, data, expected) in [
        (
            "open_cover",
            json!({ "speed": "slow" }),
            at("slow", Cover::Open),
        ),
        (
            "close_cover",
            json!({ "speed": "fast" }),
            at("fast", Cover::Close),
        ),
        (
            "set_cover_position",
            json!({ "position": 50, "speed": "slow" }),
            at("slow", half),
        ),
        ("open_cover", json!({}), Command::Cover(Cover::Open)),
        (
            "close_cover",
            json!({ "speed": "medium" }),
            Command::Cover(Cover::Close),
        ),
        (
            "set_cover_position",
            json!({ "position": 50, "speed": "Slow" }),
            Command::Cover(half),
        ),
    ] {
        call(&home, service, data.clone()).await?;
        assert_eq!(asked.try_recv()?, expected, "{service} {data}");
    }
    for (service, data, why) in [
        (
            "stop_cover",
            json!({ "speed": "slow" }),
            "does not take `speed`",
        ),
        (
            "toggle",
            json!({ "speed": "slow" }),
            "does not take `speed`",
        ),
        (
            "open_cover",
            json!({ "speed": ["slow"] }),
            "takes a text for `speed`",
        ),
    ] {
        let refused = call(&home, service, data).await.err();
        let refused = refused.map(|error| error.to_string()).unwrap_or_default();
        assert!(refused.contains(why), "{service}: {refused}");
    }
    // One that has none, or does not say so.
    for says in [has(&[]), Attributes::new()] {
        home.report(BLIND, "open", says)?;
        call(&home, "open_cover", json!({ "speed": "slow" })).await?;
        assert_eq!(one(&mut asked)?, Cover::Open);
    }
    Ok(())
}

#[tokio::test]
async fn a_toggle_goes_by_where_the_cover_is_and_whether_it_moves() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let both = Some(OPEN | CLOSE);
    let all = Some(OPEN | CLOSE | STOP);
    for (state, can, open, expected) in [
        ("closed", all, Some(0), Cover::Open),
        ("open", all, Some(100), Cover::Close),
        ("open", all, Some(40), Cover::Close),
        ("open", all, None, Cover::Close),
        ("unknown", all, None, Cover::Close),
        // It moves, and stops if it can.
        ("opening", all, Some(40), Cover::Stop),
        ("closing", all, Some(40), Cover::Stop),
        ("opening", both, Some(40), Cover::Close),
        ("closing", both, Some(40), Cover::Open),
        // It has just begun, and goes on.
        ("opening", both, Some(0), Cover::Open),
        ("closing", both, Some(100), Cover::Open),
        // One that does not say what it can do can stop.
        ("closing", None, None, Cover::Stop),
    ] {
        let mut asked = blind(&home)?;
        say(&home, state, can, open, None)?;
        call(&home, "toggle", json!({})).await?;
        assert_eq!(one(&mut asked)?, expected, "{state} {can:?} {open:?}");
        home.remove_entity(BLIND)?;
    }
    Ok(())
}

/// Stopped halfway, a cover goes the other way next time, whatever has been
/// added again in the meantime.
#[tokio::test]
async fn a_cover_that_was_stopped_goes_back() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = blind(&home)?;
    for (moves, expected) in [
        ("closing", Cover::Open),
        ("opening", Cover::Close),
        ("closing", Cover::Open),
    ] {
        say(&home, moves, None, Some(60), None)?;
        call(&home, "toggle", json!({})).await?;
        assert_eq!(one(&mut asked)?, Cover::Stop, "{moves}");
        say(&home, "open", None, Some(40), None)?;
        asked = blind(&home)?;
        call(&home, "toggle", json!({})).await?;
        assert_eq!(one(&mut asked)?, expected, "after {moves}");
    }
    // It was down in between, and has forgotten how it came there.
    for (state, open) in [("closing", 60), ("closed", 0), ("open", 40)] {
        say(&home, state, None, Some(open), None)?;
    }
    call(&home, "toggle", json!({})).await?;
    assert_eq!(one(&mut asked)?, Cover::Close);
    // Somebody has opened it all the way since, by hand.
    say(&home, "open", None, Some(100), None)?;
    call(&home, "toggle", json!({})).await?;
    assert_eq!(one(&mut asked)?, Cover::Close);
    Ok(())
}

#[tokio::test]
async fn the_slats_are_toggled_by_their_position() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = blind(&home)?;
    for (tilt, expected) in [
        (0, Cover::OpenTilt),
        (1, Cover::CloseTilt),
        (100, Cover::CloseTilt),
    ] {
        say(&home, "closed", None, None, Some(tilt))?;
        call(&home, "toggle_cover_tilt", json!({})).await?;
        assert_eq!(one(&mut asked)?, expected, "{tilt}");
    }
    // Slats that turn from one side to the other let light in halfway, and those of
    // some blinds are flat at the other end
    // (`CoverEntity._resolved_closed_tilt_positions`).
    for (positions, tilt, expected) in [
        (
            json!({ "closed_tilt_positions": [0, 100] }),
            0,
            Cover::OpenTilt,
        ),
        (
            json!({ "closed_tilt_positions": [0, 100] }),
            50,
            Cover::CloseTilt,
        ),
        (
            json!({ "closed_tilt_positions": [0, 100] }),
            100,
            Cover::OpenTilt,
        ),
        (
            json!({ "closed_tilt_positions": [100] }),
            0,
            Cover::CloseTilt,
        ),
        (
            json!({ "closed_tilt_positions": [100] }),
            100,
            Cover::OpenTilt,
        ),
        (json!({ "open_tilt_position": 0 }), 0, Cover::CloseTilt),
        (json!({ "open_tilt_position": 0 }), 100, Cover::OpenTilt),
        (json!({ "open_tilt_position": 50 }), 0, Cover::OpenTilt),
        (json!({ "open_tilt_position": 50 }), 100, Cover::CloseTilt),
    ] {
        let mut says = positions.clone();
        says["current_tilt_position"] = json!(tilt);
        let says = says.as_object().cloned().unwrap_or_default();
        home.report(BLIND, "open", says.into_iter().collect())?;
        call(&home, "toggle_cover_tilt", json!({})).await?;
        assert_eq!(one(&mut asked)?, expected, "{positions} {tilt}");
    }
    Ok(())
}

/// A cover is asked for nothing else than it can do. One that does not say so
/// can move, and to a position if it reports one.
#[tokio::test]
async fn a_cover_can_do_what_it_says() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    let mut asked = blind(&home)?;
    let to = |name: &str| json!({ name: 50 });
    let services = [
        ("open_cover", json!({}), OPEN),
        ("close_cover", json!({}), CLOSE),
        ("stop_cover", json!({}), STOP),
        ("toggle", json!({}), OPEN | CLOSE),
        ("set_cover_position", to("position"), SET_POSITION),
        ("open_cover_tilt", json!({}), OPEN_TILT),
        ("close_cover_tilt", json!({}), CLOSE_TILT),
        ("stop_cover_tilt", json!({}), STOP_TILT),
        ("toggle_cover_tilt", json!({}), OPEN_TILT | CLOSE_TILT),
        (
            "set_cover_tilt_position",
            to("tilt_position"),
            SET_TILT_POSITION,
        ),
    ];
    let moves = OPEN | CLOSE | STOP;
    let tilts = OPEN_TILT | CLOSE_TILT | STOP_TILT | SET_TILT_POSITION;
    for (said, open, tilt, can) in [
        (None, None, None, moves),
        (None, Some(5), None, moves | SET_POSITION),
        (None, None, Some(5), moves | tilts),
        (None, Some(5), Some(5), moves | SET_POSITION | tilts),
        // What it says counts, whatever else it reports.
        (Some(0), Some(5), Some(5), 0),
        (Some(OPEN), Some(5), None, OPEN),
        (Some(OPEN | CLOSE), None, None, OPEN | CLOSE),
        (Some(OPEN_TILT), None, None, OPEN_TILT),
        (Some(CLOSE_TILT), None, None, CLOSE_TILT),
        (
            Some(SET_POSITION | STOP_TILT),
            None,
            None,
            SET_POSITION | STOP_TILT,
        ),
    ] {
        say(&home, "open", said, open, tilt)?;
        for (service, data, needs) in services.clone() {
            let answer = call(&home, service, data).await;
            let case = format!("{service}: said {said:?}, {open:?}, {tilt:?}");
            if can & needs == needs {
                answer.map_err(|error| format!("{case}: {error}"))?;
                one(&mut asked).map_err(|error| format!("{case}: {error}"))?;
            } else {
                let error = answer
                    .err()
                    .ok_or_else(|| format!("{case}: it was asked"))?;
                assert_eq!(
                    error.to_string(),
                    "cover.blind: the device cannot do that",
                    "{case}"
                );
                assert!(asked.is_empty(), "{case}");
            }
        }
    }
    Ok(())
}
