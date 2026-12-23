// SPDX-License-Identifier: Apache-2.0
//! `switch.turn_on`, `turn_off` and `toggle` (`components/switch/__init__.py`).

use super::{Kind, Service};
use crate::Command;

pub const SWITCH: Kind = Kind {
    domain: "switch",
    features: |_| 0,
    services: &[
        Service {
            name: "turn_on",
            takes: &[],
            needs: &[],
            read: |_| Ok(Box::new(|_| Ok(Command::ON))),
        },
        Service {
            name: "turn_off",
            takes: &[],
            needs: &[],
            read: |_| Ok(Box::new(|_| Ok(Command::OFF))),
        },
        Service {
            name: "toggle",
            takes: &[],
            needs: &[],
            read: |_| {
                Ok(Box::new(|switch| {
                    Ok(if switch.is("on") {
                        Command::OFF
                    } else {
                        Command::ON
                    })
                }))
            },
        },
    ],
};
