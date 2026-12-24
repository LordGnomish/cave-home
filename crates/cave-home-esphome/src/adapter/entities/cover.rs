// SPDX-License-Identifier: Apache-2.0
//! Blinds, garage doors and whatever else opens and closes
//! (`components/esphome/cover.py`, `components/cover/__init__.py`).

use super::numbers::{meant, whole};
use super::{Message, assumed, set};
use crate::adapter::session::Version;
use crate::messages::{
    CoverCommandRequest, CoverStateResponse, ListEntitiesCoverResponse, Numbered,
};
use cave_home_hub::Attributes;
use cave_home_hub::command::{Cover, Percent};
use cave_home_hub::feature::cover::{
    CLOSE, CLOSE_TILT, OPEN, OPEN_TILT, SET_POSITION, SET_TILT_POSITION, STOP, STOP_TILT,
};
use serde_json::json;

const IS_OPENING: i32 = 1;
const IS_CLOSING: i32 = 2;

/// Before this version a device did not say whether it can stop. All of them
/// could.
const SAYS_WHETHER_IT_STOPS: Version = Version(1, 8);

fn features(listed: &ListEntitiesCoverResponse, version: Version) -> u32 {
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
    // Home Assistant does not ask for it yet.
    if listed.supports_stop_tilt {
        features |= STOP_TILT;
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

/// The home has seen to it that the cover can do it, by its
/// `supported_features`, and has worked out what one button for everything
/// means.
pub fn message(listed: &ListEntitiesCoverResponse, command: Cover) -> Message {
    let part = |percent: Percent| (f64::from(percent.get()) / 100.0) as f32;
    let (position, tilt) = match command {
        Cover::Open => (Some(1.0), None),
        Cover::Close => (Some(0.0), None),
        Cover::Position(percent) => (Some(part(percent)), None),
        Cover::Stop | Cover::StopTilt => (None, None),
        Cover::OpenTilt => (None, Some(1.0)),
        Cover::CloseTilt => (None, Some(0.0)),
        Cover::TiltPosition(percent) => (None, Some(part(percent))),
    };
    let command = CoverCommandRequest {
        key: listed.key,
        has_position: position.is_some(),
        position: position.unwrap_or_default(),
        has_tilt: tilt.is_some(),
        tilt: tilt.unwrap_or_default(),
        stop: command == Cover::Stop,
        device_id: listed.device_id,
        stop_tilt: command == Cover::StopTilt,
    };
    command.body()
}
