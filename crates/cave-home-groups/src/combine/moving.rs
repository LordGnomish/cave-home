// SPDX-License-Identifier: Apache-2.0
//! Several blinds, valves or fans as one.

use super::{Members, Mode, Shown, attributes, on_or_off};
use cave_home_hub::feature::{cover, fan, valve};
use serde_json::{Value, json};

/// Whether all of them are closed. One that only moves does not count.
fn is_closed(members: &Members<'_>) -> bool {
    !members.any_is("open")
}

/// What several things are that are open, closed or on the way. On the way goes
/// before all others.
fn state(members: &Members<'_>, is_closed: bool) -> String {
    let moving = ["opening", "closing"];
    let moving = moving.into_iter().find(|state| members.any_is(state));
    let at_rest = if is_closed { "closed" } else { "open" };
    moving.unwrap_or(at_rest).to_owned()
}

/// All features of each of `groups` of which any member has one.
fn features(members: &Members<'_>, groups: &[u32]) -> u32 {
    let any = |group: &&u32| !members.that_can(u64::from(**group)).0.is_empty();
    groups.iter().filter(any).fold(0, |all, group| all | group)
}

pub fn cover(members: &Members<'_>) -> Shown {
    let known = members.are_known(Mode::Any);
    let is_closed = is_closed(members);
    let position = |feature: u32, name| members.that_can(feature.into()).mean(name);
    let features = features(
        members,
        &[
            cover::OPEN | cover::CLOSE,
            cover::STOP,
            cover::SET_POSITION,
            cover::OPEN_TILT | cover::CLOSE_TILT,
            cover::STOP_TILT,
            cover::SET_TILT_POSITION,
        ],
    );
    Shown {
        is_available: members.is_available(),
        state: known.then(|| state(members, is_closed)),
        attributes: attributes([
            ("supported_features", Some(json!(features))),
            ("is_closed", known.then(|| json!(is_closed))),
            (
                "current_position",
                position(cover::SET_POSITION, "current_position"),
            ),
            (
                "current_tilt_position",
                position(cover::SET_TILT_POSITION, "current_tilt_position"),
            ),
        ]),
    }
}

pub fn valve(members: &Members<'_>) -> Shown {
    let position = members.mean("current_position");
    let known = members.are_known(Mode::Any);
    let is_closed = position.as_ref().map_or_else(
        || known.then(|| is_closed(members)),
        |position| Some(position.as_f64() == Some(0.0)),
    );
    let features = features(
        members,
        &[valve::OPEN | valve::CLOSE, valve::STOP, valve::SET_POSITION],
    );
    Shown {
        is_available: members.is_available(),
        state: is_closed.map(|is_closed| state(members, is_closed)),
        attributes: attributes([
            ("supported_features", Some(json!(features))),
            ("is_closed", is_closed.map(Value::from)),
            ("current_position", position),
        ]),
    }
}

pub fn fan(members: &Members<'_>) -> Shown {
    let with_speeds = members.that_can(fan::SET_SPEED.into());
    let features = features(
        members,
        &[
            fan::SET_SPEED,
            fan::DIRECTION,
            fan::OSCILLATE,
            fan::TURN_OFF,
            fan::TURN_ON,
        ],
    );
    // The steps of all of them, if they have the same, and otherwise any speed.
    let steps = with_speeds.numbers("percentage_step");
    let step = match steps.split_first() {
        Some((first, others))
            if *first > 0.0 && others.iter().all(|step| step.total_cmp(first).is_eq()) =>
        {
            100.0 / (100.0 / first).round_ties_even().max(1.0)
        }
        _ => 1.0,
    };
    let most = |feature: u32, name| members.that_can(feature.into()).most(name);
    let has_speeds = !with_speeds.0.is_empty();
    Shown {
        is_available: members.is_available(),
        state: members
            .are_known(Mode::Any)
            .then(|| on_or_off(members.any_is("on"))),
        attributes: attributes([
            ("supported_features", Some(json!(features))),
            ("percentage", with_speeds.mean("percentage")),
            ("percentage_step", has_speeds.then(|| json!(step))),
            ("direction", most(fan::DIRECTION, "direction")),
            ("oscillating", most(fan::OSCILLATE, "oscillating")),
        ]),
    }
}
