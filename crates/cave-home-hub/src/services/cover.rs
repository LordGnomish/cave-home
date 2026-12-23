// SPDX-License-Identifier: Apache-2.0
//! `cover.open_cover`, `close_cover`, `stop_cover`, `set_cover_position` with a
//! `position` from 0 (closed) to 100, `toggle`, and the same for the slats
//! (`components/cover/__init__.py`).

use super::fields::{Fields, byte, whole, within};
use super::{Ask, Entity, Kind, Service};
use crate::Command;
use crate::command::{Cover, Percent};
use crate::feature::cover::{
    CLOSE, CLOSE_TILT, OPEN, OPEN_TILT, SET_POSITION, SET_TILT_POSITION, STOP, STOP_TILT,
};

pub const COVER: Kind = Kind {
    domain: "cover",
    features,
    services: &[
        simple("open_cover", &[OPEN], |_| Ok(always(Cover::Open))),
        simple("close_cover", &[CLOSE], |_| Ok(always(Cover::Close))),
        simple("stop_cover", &[STOP], |_| Ok(always(Cover::Stop))),
        simple("toggle", &[OPEN | CLOSE], |_| {
            Ok(Box::new(|cover| Ok(Command::Cover(toggled(cover)))))
        }),
        Service {
            name: "set_cover_position",
            takes: &[&["position"]],
            needs: &[SET_POSITION],
            read: |fields| Ok(always(Cover::Position(percent(fields, "position")?))),
        },
        simple("open_cover_tilt", &[OPEN_TILT], |_| {
            Ok(always(Cover::OpenTilt))
        }),
        simple("close_cover_tilt", &[CLOSE_TILT], |_| {
            Ok(always(Cover::CloseTilt))
        }),
        simple("stop_cover_tilt", &[STOP_TILT], |_| {
            Ok(always(Cover::StopTilt))
        }),
        simple("toggle_cover_tilt", &[OPEN_TILT | CLOSE_TILT], |_| {
            Ok(Box::new(|cover| {
                let is_closed = cover.number("current_tilt_position") == Some(0.0);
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
                Ok(always(Cover::TiltPosition(percent(
                    fields,
                    "tilt_position",
                )?)))
            },
        },
    ],
};

/// A service that takes nothing besides whom it is for.
const fn simple(
    name: &'static str,
    needs: &'static [u32],
    read: fn(Fields<'_>) -> Result<Ask, String>,
) -> Service {
    Service {
        name,
        takes: &[],
        needs,
        read,
    }
}

/// Whatever the cover does at the moment.
fn always(command: Cover) -> Ask {
    Box::new(move |_| Ok(Command::Cover(command)))
}

fn percent(fields: Fields<'_>, name: &str) -> Result<Percent, String> {
    let value = within(name, whole(name, fields.need(name)?)?, 0.0..=100.0)?;
    Percent::new(byte(value)).ok_or_else(|| format!("takes 0 to 100 for `{name}`"))
}

/// `CoverEntity.supported_features` of a cover that does not say.
fn features(cover: &Entity) -> u32 {
    let mut features = OPEN | CLOSE | STOP;
    if cover.number("current_position").is_some() {
        features |= SET_POSITION;
    }
    if cover.number("current_tilt_position").is_some() {
        features |= OPEN_TILT | CLOSE_TILT | STOP_TILT | SET_TILT_POSITION;
    }
    features
}

/// `CoverEntity._get_toggle_function`: one that moves stops if it can, and the
/// next time it moves the other way.
fn toggled(cover: &Entity) -> Cover {
    let (opens, closes) = (cover.is("opening"), cover.is("closing"));
    let can = cover.features().unwrap_or_else(|| features(cover));
    if can & STOP != 0 && (opens || closes) {
        Cover::Stop
    } else if cover.is("closed") || closes {
        Cover::Open
    } else if opens || cover.number("current_position") == Some(100.0) {
        Cover::Close
    } else if cover.was_closing {
        Cover::Open
    } else {
        Cover::Close
    }
}
