// SPDX-License-Identifier: Apache-2.0
//! `vacuum`: `start`, `pause`, `stop`, `return_to_base`, `clean_spot`, `locate`
//! and `set_fan_speed` with a `fan_speed` (`components/vacuum/__init__.py`).

use super::{Kind, Service, always, plain};
use crate::Command;
use crate::command::Vacuum;
use crate::feature::vacuum::{CLEAN_SPOT, FAN_SPEED, LOCATE, PAUSE, RETURN_HOME, START, STOP};

pub const VACUUM: Kind = Kind {
    domain: "vacuum",
    features: |_| 0,
    services: &[
        plain("start", &[START], |_| {
            Ok(always(Command::Vacuum(Vacuum::Start)))
        }),
        plain("pause", &[PAUSE], |_| {
            Ok(always(Command::Vacuum(Vacuum::Pause)))
        }),
        plain("stop", &[STOP], |_| {
            Ok(always(Command::Vacuum(Vacuum::Stop)))
        }),
        plain("return_to_base", &[RETURN_HOME], |_| {
            Ok(always(Command::Vacuum(Vacuum::ReturnToBase)))
        }),
        plain("clean_spot", &[CLEAN_SPOT], |_| {
            Ok(always(Command::Vacuum(Vacuum::CleanSpot)))
        }),
        plain("locate", &[LOCATE], |_| {
            Ok(always(Command::Vacuum(Vacuum::Locate)))
        }),
        Service {
            name: "set_fan_speed",
            takes: &[&["fan_speed"]],
            needs: &[FAN_SPEED],
            read: |fields| {
                let speed = fields.need("fan_speed")?.text()?;
                Ok(always(Command::Vacuum(Vacuum::FanSpeed(speed))))
            },
        },
    ],
};
