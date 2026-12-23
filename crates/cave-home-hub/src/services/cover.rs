// SPDX-License-Identifier: Apache-2.0
//! `cover.open_cover`, `close_cover`, `stop_cover`, `set_cover_position` with a
//! `position` from 0 (closed) to 100, `toggle`, and the same for the slats
//! (`components/cover/__init__.py`). The ones that move it somewhere can have a
//! `speed` as well (`components/cover/services.py`, release 2026.12.3).

use super::{Choose, Kind, Service, always, is_closed, plain};
use crate::command::Cover;
use crate::feature::cover::{
    CLOSE, CLOSE_TILT, OPEN, OPEN_TILT, SET_POSITION, SET_TILT_POSITION, SPEED, STOP, STOP_TILT,
};
use crate::service::{Entity, Field, Fields};
use crate::{Attributes, Command};
use serde_json::Value;

pub const COVER: Kind = Kind {
    domain: "cover",
    features,
    services: &[
        Service {
            name: "open_cover",
            takes: &[&["speed"]],
            needs: &[OPEN],
            read: |fields| moved(fields, Cover::Open),
        },
        Service {
            name: "close_cover",
            takes: &[&["speed"]],
            needs: &[CLOSE],
            read: |fields| moved(fields, Cover::Close),
        },
        plain("stop_cover", &[STOP], |_| {
            Ok(always(Command::Cover(Cover::Stop)))
        }),
        plain("toggle", &[OPEN | CLOSE], |_| {
            Ok(Box::new(|cover| Ok(Command::Cover(toggled(cover)))))
        }),
        Service {
            name: "set_cover_position",
            takes: &[&["position"], &["speed"]],
            needs: &[SET_POSITION],
            read: |fields| {
                let position = fields.need("position")?.percent()?;
                moved(fields, Cover::Position(position))
            },
        },
        plain("open_cover_tilt", &[OPEN_TILT], |_| {
            Ok(always(Command::Cover(Cover::OpenTilt)))
        }),
        plain("close_cover_tilt", &[CLOSE_TILT], |_| {
            Ok(always(Command::Cover(Cover::CloseTilt)))
        }),
        plain("stop_cover_tilt", &[STOP_TILT], |_| {
            Ok(always(Command::Cover(Cover::StopTilt)))
        }),
        plain("toggle_cover_tilt", &[OPEN_TILT | CLOSE_TILT], |_| {
            Ok(Box::new(|cover| {
                Ok(Command::Cover(if is_tilt_closed(cover) {
                    Cover::OpenTilt
                } else {
                    Cover::CloseTilt
                }))
            }))
        }),
        Service {
            name: "set_cover_tilt_position",
            takes: &[&["tilt_position"]],
            needs: &[SET_TILT_POSITION],
            read: |fields| {
                let tilt = fields.need("tilt_position")?.percent()?;
                Ok(always(Command::Cover(Cover::TiltPosition(tilt))))
            },
        },
    ],
};

/// Move a cover `to` there, at the `speed` of the call if it has that one. One
/// that has not moves as it likes (`CoverEntity._without_unsupported_speed`).
fn moved(fields: Fields<'_>, to: Cover) -> Result<Choose, String> {
    let speed = fields.get("speed").map(Field::text).transpose()?;
    Ok(Box::new(move |cover| {
        let speeds = cover.words("supported_speeds");
        let speed = speed.clone().filter(|speed| speeds.contains(&&**speed));
        Ok(speed.map_or(Command::Cover(to), |speed| Command::CoverAtSpeed(to, speed)))
    }))
}

/// `CoverEntity.supported_features` of a cover that does not say.
fn features(said: &Attributes) -> u32 {
    let has_said = |name: &str| said.get(name).is_some_and(Value::is_number);
    let mut features = OPEN | CLOSE | STOP;
    let speeds = said.get("supported_speeds").and_then(Value::as_array);
    if speeds.is_some_and(|speeds| !speeds.is_empty()) {
        features |= SPEED;
    }
    if has_said("current_position") {
        features |= SET_POSITION;
    }
    if has_said("current_tilt_position") {
        features |= OPEN_TILT | CLOSE_TILT | STOP_TILT | SET_TILT_POSITION;
    }
    features
}

/// Whether the slats let in as little light as they can
/// (`CoverEntity._resolved_closed_tilt_positions`): at one of the
/// `closed_tilt_positions`, or at 0 if the cover does not say, and at the other
/// end if they are open there.
fn is_tilt_closed(cover: &Entity) -> bool {
    let tilt = cover.number("current_tilt_position");
    let closed = cover.state.attributes.get("closed_tilt_positions");
    if let Some(closed) = closed.and_then(Value::as_array) {
        return closed.iter().any(|position| position.as_f64() == tilt);
    }
    let is_open_at_0 = cover.number("open_tilt_position") == Some(0.0);
    tilt == Some(if is_open_at_0 { 100.0 } else { 0.0 })
}

/// `CoverEntity._get_toggle_function`: one that moves stops if it can, and the
/// next time it moves the other way.
fn toggled(cover: &Entity) -> Cover {
    let (opens, closes) = (cover.is("opening"), cover.is("closing"));
    let is_open = cover.number("current_position") == Some(100.0);
    let can = cover.features();
    let can = can.unwrap_or_else(|| features(&cover.state.attributes));
    if can & STOP != 0 && (opens || closes) {
        Cover::Stop
    } else if is_closed(cover) || closes || (cover.was_closing && !is_open) {
        Cover::Open
    } else {
        Cover::Close
    }
}
