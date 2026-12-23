// SPDX-License-Identifier: Apache-2.0
//! `cover.open_cover`, `close_cover`, `stop_cover`, `set_cover_position` with a
//! `position` from 0 (closed) to 100, `toggle`, and the same for the slats
//! (`components/cover/__init__.py`).

use super::{Kind, Service, always, is_closed, plain};
use crate::command::Cover;
use crate::feature::cover::{
    CLOSE, CLOSE_TILT, OPEN, OPEN_TILT, SET_POSITION, SET_TILT_POSITION, STOP, STOP_TILT,
};
use crate::service::Entity;
use crate::{Attributes, Command};
use serde_json::Value;

pub const COVER: Kind = Kind {
    domain: "cover",
    features,
    services: &[
        plain("open_cover", &[OPEN], |_| {
            Ok(always(Command::Cover(Cover::Open)))
        }),
        plain("close_cover", &[CLOSE], |_| {
            Ok(always(Command::Cover(Cover::Close)))
        }),
        plain("stop_cover", &[STOP], |_| {
            Ok(always(Command::Cover(Cover::Stop)))
        }),
        plain("toggle", &[OPEN | CLOSE], |_| {
            Ok(Box::new(|cover| Ok(Command::Cover(toggled(cover)))))
        }),
        Service {
            name: "set_cover_position",
            takes: &[&["position"]],
            needs: &[SET_POSITION],
            read: |fields| {
                let position = fields.need("position")?.percent()?;
                Ok(always(Command::Cover(Cover::Position(position))))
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
                // Slats that let the light in halfway are closed at both ends.
                let tilt = cover.number("current_tilt_position");
                let closed = cover.state.attributes.get("closed_tilt_positions");
                let is_closed = tilt.is_some_and(|tilt| {
                    closed.and_then(Value::as_array).map_or_else(
                        || tilt == 0.0,
                        |closed| closed.iter().any(|end| end.as_f64() == Some(tilt)),
                    )
                });
                Ok(Command::Cover(if is_closed {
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

/// `CoverEntity.supported_features` of a cover that does not say.
fn features(said: &Attributes) -> u32 {
    let has_said = |name: &str| said.get(name).is_some_and(Value::is_number);
    let mut features = OPEN | CLOSE | STOP;
    if has_said("current_position") {
        features |= SET_POSITION;
    }
    if has_said("current_tilt_position") {
        features |= OPEN_TILT | CLOSE_TILT | STOP_TILT | SET_TILT_POSITION;
    }
    features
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
