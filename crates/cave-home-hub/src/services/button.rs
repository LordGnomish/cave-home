// SPDX-License-Identifier: Apache-2.0
//! `button.press` (`components/button/__init__.py`).

use super::{Kind, plain};
use crate::Command;

pub const BUTTON: Kind = Kind {
    domain: "button",
    features: |_| 0,
    services: &[plain("press", &[], |_| {
        Ok(Box::new(|_| Ok(Command::Press)))
    })],
};
