// SPDX-License-Identifier: Apache-2.0
//! `switch.turn_on`, `turn_off` and `toggle` (`components/switch/__init__.py`).

use super::{Kind, always, plain};
use crate::Command;

pub const SWITCH: Kind = Kind {
    domain: "switch",
    features: |_| 0,
    services: &[
        plain("turn_on", &[], |_| Ok(always(Command::ON))),
        plain("turn_off", &[], |_| Ok(always(Command::OFF))),
        plain("toggle", &[], |_| {
            Ok(Box::new(|switch| {
                Ok(if switch.is("on") {
                    Command::OFF
                } else {
                    Command::ON
                })
            }))
        }),
    ],
};
