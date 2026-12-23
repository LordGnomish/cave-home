// SPDX-License-Identifier: Apache-2.0
//! `scene.turn_on` with a `transition` in seconds, for the scenes that a device
//! has (`components/scene/__init__.py`).

use super::{Kind, Service, transition};
use crate::Command;

pub const SCENE: Kind = Kind {
    domain: "scene",
    features: |_| 0,
    services: &[Service {
        name: "turn_on",
        takes: &[&["transition"]],
        needs: &[],
        read: |fields| {
            let time = fields.get("transition").map(transition).transpose()?;
            Ok(Box::new(move |_| Ok(Command::Activate(time))))
        },
    }],
};
