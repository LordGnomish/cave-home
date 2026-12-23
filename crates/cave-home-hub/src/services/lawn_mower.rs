// SPDX-License-Identifier: Apache-2.0
//! `lawn_mower`: `start_mowing`, `pause` and `dock`
//! (`components/lawn_mower/__init__.py`).

use super::{Kind, always, plain};
use crate::Command;
use crate::command::LawnMower;
use crate::feature::lawn_mower::{DOCK, PAUSE, START_MOWING};

pub const LAWN_MOWER: Kind = Kind {
    domain: "lawn_mower",
    features: |_| 0,
    services: &[
        plain("start_mowing", &[START_MOWING], |_| {
            Ok(always(Command::LawnMower(LawnMower::Start)))
        }),
        plain("pause", &[PAUSE], |_| {
            Ok(always(Command::LawnMower(LawnMower::Pause)))
        }),
        plain("dock", &[DOCK], |_| {
            Ok(always(Command::LawnMower(LawnMower::Dock)))
        }),
    ],
};
