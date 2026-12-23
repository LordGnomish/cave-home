// SPDX-License-Identifier: Apache-2.0
//! Blinds, garage doors and whatever else opens and closes
//! (`components/esphome/cover.py`, `components/cover/__init__.py`).

use super::numbers::{meant, whole};
use super::{Message, assumed, set};
use crate::adapter::line::Refusal;
use crate::adapter::session::Version;
use crate::adapter::wish::CoverWish;
use crate::messages::{
    CoverCommandRequest, CoverStateResponse, ListEntitiesCoverResponse, Numbered,
};
use cave_home_hub::Attributes;
use serde_json::json;

pub const IS_OPENING: i32 = 1;
pub const IS_CLOSING: i32 = 2;

/// Before this version a device did not say whether it can stop. All of them
/// could.
const SAYS_WHETHER_IT_STOPS: Version = Version(1, 8);

/// `CoverEntityFeature`
const OPEN: u8 = 1;
const CLOSE: u8 = 2;
const SET_POSITION: u8 = 4;
const STOP: u8 = 8;
const OPEN_TILT: u8 = 16;
const CLOSE_TILT: u8 = 32;
const SET_TILT_POSITION: u8 = 128;

fn features(listed: &ListEntitiesCoverResponse, version: Version) -> u8 {
    let mut features = OPEN | CLOSE;
    if listed.supports_stop || version < SAYS_WHETHER_IT_STOPS {
        features |= STOP;
    }
    if listed.supports_position {
        features |= SET_POSITION;
    }
    if listed.supports_tilt {
        features |= OPEN_TILT | CLOSE_TILT | SET_TILT_POSITION;
    }
    features
}

/// From 0 for closed to 100 for open.
fn percent(part: f32) -> i32 {
    whole(meant(part) * 100.0)
}

pub fn shown(
    listed: &ListEntitiesCoverResponse,
    version: Version,
    state: Option<&CoverStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    set(
        attributes,
        "supported_features",
        json!(features(listed, version)),
    );
    assumed(attributes, listed.assumed_state);
    let is_closed = state.map(|is| is.position == 0.0);
    set(attributes, "is_closed", json!(is_closed));
    let state = state?;
    if listed.supports_position {
        set(
            attributes,
            "current_position",
            json!(percent(state.position)),
        );
    }
    if listed.supports_tilt {
        set(
            attributes,
            "current_tilt_position",
            json!(percent(state.tilt)),
        );
    }
    let word = match state.current_operation {
        IS_OPENING => "opening",
        IS_CLOSING => "closing",
        _ if is_closed? => "closed",
        _ => "open",
    };
    Some(word.to_owned())
}

pub fn message(
    listed: &ListEntitiesCoverResponse,
    version: Version,
    state: Option<&CoverStateResponse>,
    was_closing: bool,
    wish: CoverWish,
) -> Result<Message, Refusal> {
    let features = features(listed, version);
    let needed = match wish {
        CoverWish::Open | CoverWish::Close | CoverWish::Toggle => OPEN | CLOSE,
        CoverWish::Stop => STOP,
        CoverWish::Position(_) => SET_POSITION,
        CoverWish::OpenTilt | CoverWish::CloseTilt | CoverWish::ToggleTilt => {
            OPEN_TILT | CLOSE_TILT
        }
        CoverWish::TiltPosition(_) => SET_TILT_POSITION,
        // No device of this family can.
        CoverWish::StopTilt => return Err(Refusal::NotSupported),
    };
    if features & needed != needed {
        return Err(Refusal::NotSupported);
    }
    let wish = match wish {
        CoverWish::Toggle => toggled(listed, state, features, was_closing),
        CoverWish::ToggleTilt if state.is_some_and(|is| percent(is.tilt) == 0) => {
            CoverWish::OpenTilt
        }
        CoverWish::ToggleTilt => CoverWish::CloseTilt,
        wish => wish,
    };
    let part = |percent: u8| (f64::from(percent) / 100.0) as f32;
    let (position, tilt) = match wish {
        CoverWish::Open => (Some(1.0), None),
        CoverWish::Close => (Some(0.0), None),
        CoverWish::Position(percent) => (Some(part(percent)), None),
        CoverWish::OpenTilt => (None, Some(1.0)),
        CoverWish::CloseTilt => (None, Some(0.0)),
        CoverWish::TiltPosition(percent) => (None, Some(part(percent))),
        _ => (None, None),
    };
    let command = CoverCommandRequest {
        key: listed.key,
        has_position: position.is_some(),
        position: position.unwrap_or_default(),
        has_tilt: tilt.is_some(),
        tilt: tilt.unwrap_or_default(),
        stop: wish == CoverWish::Stop,
        device_id: listed.device_id,
    };
    Ok(command.body())
}

/// One button for a door: it stops what moves, or turns it round if it cannot
/// be stopped; opens what is closed, and closes what is open or was opening
/// last (`_get_toggle_function`).
fn toggled(
    listed: &ListEntitiesCoverResponse,
    state: Option<&CoverStateResponse>,
    features: u8,
    was_closing: bool,
) -> CoverWish {
    let operation = state.map(|is| is.current_operation);
    if features & STOP != 0 && matches!(operation, Some(IS_OPENING | IS_CLOSING)) {
        CoverWish::Stop
    } else if operation == Some(IS_CLOSING) || state.is_some_and(|is| is.position == 0.0) {
        CoverWish::Open
    } else if operation == Some(IS_OPENING)
        || state.is_some_and(|is| listed.supports_position && percent(is.position) == 100)
        || !was_closing
    {
        CoverWish::Close
    } else {
        CoverWish::Open
    }
}
