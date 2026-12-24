// SPDX-License-Identifier: Apache-2.0
//! `valve.open_valve`, `close_valve`, `stop_valve`, `set_valve_position` with a
//! `position` from 0 (closed) to 100, and `toggle`
//! (`components/valve/services.py`).
//!
//! A toggle opens a valve that is closed. Home Assistant closes one that knows
//! positions and has never said that it moves once more.

use super::{Choose, Kind, Service, is_closed, plain};
use crate::Command;
use crate::command::{Percent, Valve};
use crate::feature::valve::{CLOSE, OPEN, SET_POSITION, STOP};
use crate::service::Entity;

pub const VALVE: Kind = Kind {
    domain: "valve",
    features: |_| 0,
    services: &[
        plain("open_valve", &[OPEN], |_| Ok(choose(opened))),
        plain("close_valve", &[CLOSE], |_| Ok(choose(closed))),
        plain("stop_valve", &[STOP], |_| Ok(choose(|_| Valve::Stop))),
        Service {
            name: "set_valve_position",
            takes: &[&["position"]],
            needs: &[SET_POSITION],
            read: |fields| {
                let position = Valve::Position(fields.need("position")?.percent()?);
                Ok(Box::new(move |_| Ok(Command::Valve(position))))
            },
        },
        plain("toggle", &[OPEN | CLOSE], |_| Ok(choose(toggled))),
    ],
};

fn choose(command: fn(&Entity) -> Valve) -> Choose {
    Box::new(move |valve| Ok(Command::Valve(command(valve))))
}

/// `ValveEntity.async_handle_open_valve`.
fn opened(valve: &Entity) -> Valve {
    at_the_end(valve, 100).unwrap_or(Valve::Open)
}

/// `ValveEntity.async_handle_close_valve`.
fn closed(valve: &Entity) -> Valve {
    at_the_end(valve, 0).unwrap_or(Valve::Close)
}

/// The position `end`, for a valve that knows positions.
fn at_the_end(valve: &Entity, end: u8) -> Option<Valve> {
    let position = Percent::new(end).map(Valve::Position);
    position.filter(|_| valve.can(SET_POSITION))
}

/// `ValveEntity.async_toggle`: one that moves stops if it can, and the next
/// time it moves the other way.
fn toggled(valve: &Entity) -> Valve {
    if valve.can(STOP) && (valve.is("opening") || valve.is("closing")) {
        Valve::Stop
    } else if is_closed(valve) || valve.was_closing {
        opened(valve)
    } else {
        closed(valve)
    }
}
