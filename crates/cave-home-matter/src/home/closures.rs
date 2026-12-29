// SPDX-License-Identifier: Apache-2.0
//! Things that open and close as Matter has them since 1.5: garage doors,
//! gates, roof windows, and blinds again (`MatterClosure` in
//! `components/matter/cover.py` of Home Assistant).
//!
//! One endpoint is the whole thing. It knows whether it is open, and little
//! about how far. That is what the panels are for, endpoints below it: one
//! moves it up and down or to the side, another one turns its slats.

use super::picture::{FEATURES, Picture};
use super::states::{Shown, of_a_cover};
use super::tell::Tell;
use crate::im::{Command, nothing};
use crate::tlv::Value;
use cave_home_hub::command::Cover;
use cave_home_hub::feature::cover::{CLOSE, OPEN, SET_POSITION, SET_TILT_POSITION, STOP};
use cave_home_hub::{Attributes, ControlError};
use serde_json::json;

/// The whole thing, and one panel of it.
pub const CLOSURE: u32 = 0x0104;
const PANEL: u32 = 0x0105;

/// The feature of both that they have a position. The next one is a latch.
pub const HAS_POSITION: u32 = 0x01;
const HAS_LATCH: u32 = 0x02;
/// The whole thing is there at once, and nothing stops it.
const IS_INSTANT: u32 = 0x04;
/// A panel counts in a unit, and it changes how much gets through.
const HAS_UNIT: u32 = 0x04;
const MODULATES: u32 = 0x80;

/// The latch can be opened from afar.
const UNLATCHES: u8 = 0x02;

/// The words of the lists that say what a closure is (`TagList`).
const KINDS_OF_CLOSURES: u32 = 68;
const DIRECTIONS: u32 = 69;
const KINDS_OF_BLINDS: u32 = 70;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Up and down, to the side, or round.
    Position,
    Tilt,
}

/// The words of `endpoint` that everybody knows: the list and the word.
fn words(picture: &Picture, endpoint: u16) -> Vec<(u32, u32)> {
    let tags = picture.tags(endpoint).into_iter();
    let known = tags.filter(|tag| !tag.is_own);
    known.map(|tag| (tag.list, tag.word)).collect()
}

/// What it is for Home Assistant. The more exact list counts more.
fn class(picture: &Picture, endpoint: u16) -> Option<&'static str> {
    let words = words(picture, endpoint);
    let blind = |(list, word): &(u32, u32)| match (*list, *word) {
        (KINDS_OF_BLINDS, 0 | 3) => Some("blind"),
        (KINDS_OF_BLINDS, 1) => Some("awning"),
        (KINDS_OF_BLINDS, 2) => Some("shutter"),
        (KINDS_OF_BLINDS, 4) => Some("curtain"),
        _ => None,
    };
    let any = |(list, word): &(u32, u32)| match (*list, *word) {
        (KINDS_OF_CLOSURES, 1) => Some("window"),
        (KINDS_OF_CLOSURES, 4) => Some("gate"),
        (KINDS_OF_CLOSURES, 5) => Some("garage"),
        (KINDS_OF_CLOSURES, 6) => Some("door"),
        _ => None,
    };
    words
        .iter()
        .find_map(blind)
        .or_else(|| words.iter().find_map(any))
}

/// What a structure says in the field `name`, for a position that is the
/// first one and for a latch the second.
fn position(state: Option<&Value>) -> Option<u16> {
    state?.get(0)?.number()
}

fn is_latched(state: Option<&Value>) -> bool {
    state.and_then(|state| state.get(1)?.truth()) == Some(true)
}

fn has(picture: &Picture, endpoint: u16, cluster: u32, feature: u32) -> bool {
    let features = picture.number(endpoint, cluster, FEATURES).unwrap_or(0_u32);
    features & feature == feature
}

/// Whether the latch in `state` has to be opened to move, and can be from
/// afar. `modes` is the attribute that says so.
fn unlatch(
    picture: &Picture,
    (endpoint, cluster, modes): (u16, u32, u32),
    state: Option<&Value>,
) -> Option<Value> {
    let can = picture.number(endpoint, cluster, modes).unwrap_or(0_u8);
    let is_needed =
        is_latched(state) && has(picture, endpoint, cluster, HAS_LATCH) && can & UNLATCHES != 0;
    is_needed.then_some(Value::Bool(false))
}

/// The panel of `whole` that does this. If there are several it is the first.
fn panel(picture: &Picture, whole: u16, role: Role) -> Option<u16> {
    let does = |panel: &u16| {
        let direction =
            words(picture, *panel)
                .into_iter()
                .find_map(|(list, word)| match (list, word) {
                    (DIRECTIONS, 0 | 2 | 3) => Some(Role::Position),
                    (DIRECTIONS, 1) => Some(Role::Tilt),
                    _ => None,
                });
        has(picture, *panel, PANEL, HAS_POSITION) && direction == Some(role)
    };
    picture.parts_of(whole).into_iter().find(does)
}

/// Whether `panel` turns slats from one side to the other: closed at both ends
/// and open in the middle.
fn has_two_sides(picture: &Picture, panel: u16) -> bool {
    let number = |attribute| picture.number::<u8>(panel, PANEL, attribute);
    let range = picture.get(panel, PANEL, 5);
    let end = |name| range.and_then(|range| range.get(name)?.number::<i32>());
    has(picture, panel, PANEL, MODULATES | HAS_UNIT)
        // It turns slats, and counts in degrees.
        && (number(10), number(4)) == (Some(0), Some(1))
        && (end(0), end(1)) == (Some(-90), Some(90))
}

/// How far `panel` is open in percent, if its state is `attribute`.
fn open(picture: &Picture, panel: u16, role: Role, attribute: u32) -> Option<u16> {
    let closed = position(picture.get(panel, PANEL, attribute))?.min(10_000);
    Some(if role == Role::Tilt && has_two_sides(picture, panel) {
        (5000 - closed.abs_diff(5000)) / 50
    } else {
        100 - closed / 100
    })
}

/// Whether it moves, or is about to.
fn is_moving(picture: &Picture, whole: u16) -> bool {
    matches!(picture.number::<u8>(whole, CLOSURE, 1), Some(1 | 2))
}

/// Where it is and where it goes to as a whole: 0 is closed and 1 open.
fn places(picture: &Picture, whole: u16) -> (Option<u16>, Option<u16>) {
    let place = |attribute| position(picture.get(whole, CLOSURE, attribute));
    (place(3), place(4))
}

/// Whether it opens (`true`) or closes at the moment.
fn direction(picture: &Picture, whole: u16) -> Option<bool> {
    if !is_moving(picture, whole) {
        return None;
    }
    let (place, goal) = places(picture, whole);
    match goal {
        Some(1) => return Some(true),
        Some(0) => return Some(false),
        _ => {}
    }
    let moves = [Role::Position, Role::Tilt]
        .into_iter()
        .find_map(|role| Some((panel(picture, whole, role)?, role)));
    if let Some((panel, role)) = moves {
        let now = open(picture, panel, role, 0)?;
        let then = open(picture, panel, role, 1)?;
        return (now != then).then_some(then > now);
    }
    // For somebody on foot, or for some air: that is somewhere in between.
    match (goal, place) {
        (Some(2..=4), Some(0)) => Some(true),
        (Some(2..=4), Some(1)) => Some(false),
        _ => None,
    }
}

pub fn shown(picture: &Picture, whole: u16) -> Shown {
    let state = match (direction(picture, whole), places(picture, whole).0) {
        (Some(true), _) => Some("opening"),
        (Some(false), _) => Some("closing"),
        (None, Some(0)) => Some("closed"),
        (None, Some(1..=5)) => Some("open"),
        _ => None,
    };
    let mut features = OPEN | CLOSE;
    if !has(picture, whole, CLOSURE, IS_INSTANT) {
        features |= STOP;
    }
    let mut attributes = Attributes::new();
    for (role, feature, name) in [
        (Role::Position, SET_POSITION, "current_position"),
        (Role::Tilt, SET_TILT_POSITION, "current_tilt_position"),
    ] {
        if let Some(panel) = panel(picture, whole, role) {
            features |= feature;
            let open = open(picture, panel, role, 0);
            attributes.insert(name.to_owned(), json!(open));
        }
    }
    let is_closed = places(picture, whole).0.filter(|place| *place <= 5);
    attributes.extend(of_a_cover(features, is_closed.map(|place| place == 0)));
    if let Some(class) = class(picture, whole) {
        attributes.insert("device_class".to_owned(), json!(class));
    }
    (state.map(str::to_owned), attributes)
}

/// What to tell it for `asked`.
///
/// # Errors
/// It has no part for that.
pub fn tell(picture: &Picture, whole: u16, asked: Cover) -> Result<Vec<Tell>, ControlError> {
    match asked {
        Cover::Open => Ok(move_to(picture, whole, 1)),
        Cover::Close => Ok(move_to(picture, whole, 0)),
        Cover::Stop => Ok(vec![stop(whole)]),
        Cover::Position(open) => set(picture, whole, Role::Position, open.get()),
        Cover::TiltPosition(open) => set(picture, whole, Role::Tilt, open.get()),
        Cover::OpenTilt | Cover::CloseTilt | Cover::StopTilt => Err(ControlError::NotSupported),
    }
}

const fn command(endpoint: u16, cluster: u32, command: u32) -> Command {
    Command {
        endpoint,
        cluster,
        command,
    }
}

const fn stop(whole: u16) -> Tell {
    Tell::Do(command(whole, CLOSURE, 0), nothing())
}

/// Close it (0) or open it (1), if it is not that way.
fn move_to(picture: &Picture, whole: u16, goal: u16) -> Vec<Tell> {
    let state = picture.get(whole, CLOSURE, 3);
    let is_moving = is_moving(picture, whole);
    if position(state) == Some(goal) {
        if !is_moving {
            return Vec::new();
        }
        // It is about to leave, and does not take a command to go to where it
        // is while it is latched there.
        if is_latched(state) && !has(picture, whole, CLOSURE, IS_INSTANT) {
            return vec![stop(whole)];
        }
    }
    let latch = unlatch(picture, (whole, CLOSURE, 5), state);
    let fields = Value::structure([(0, Some(Value::from(goal))), (1, latch)]);
    vec![Tell::DoAtOnce(command(whole, CLOSURE, 1), fields)]
}

/// Have a panel be open by `open` percent.
fn set(picture: &Picture, whole: u16, role: Role, open: u8) -> Result<Vec<Tell>, ControlError> {
    let panel = panel(picture, whole, role).ok_or(ControlError::NotSupported)?;
    let state = picture.get(panel, PANEL, 0);
    let (now, open) = (position(state), u16::from(open));
    let goal = if role == Role::Tilt && has_two_sides(picture, panel) {
        // Slats stay on the side they are on.
        let is_beyond = now.is_some_and(|now| now > 5000);
        if is_beyond {
            10_000 - open * 50
        } else {
            open * 50
        }
    } else {
        (100 - open) * 100
    };
    let latch = unlatch(picture, (panel, PANEL, 11), state).filter(|_| now != Some(goal));
    let fields = Value::structure([(0, Some(Value::from(goal))), (1, latch)]);
    Ok(vec![Tell::DoAtOnce(command(panel, PANEL, 0), fields)])
}
