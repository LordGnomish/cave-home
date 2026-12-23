// SPDX-License-Identifier: Apache-2.0
//! `number.set_value` with a `value` from `min` to `max`, which are 0 and 100
//! for one that does not say (`components/number/__init__.py`).

use super::fields::number;
use super::{Kind, Service};
use crate::Command;

pub const NUMBER: Kind = Kind {
    domain: "number",
    features: |_| 0,
    services: &[Service {
        name: "set_value",
        takes: &[&["value"]],
        needs: &[],
        read: |fields| {
            let value = number("value", fields.need("value")?)?;
            Ok(Box::new(move |device| {
                let value = device.within("value", value, ("min", 0.0), ("max", 100.0))?;
                Ok(Command::Number(value))
            }))
        },
    }],
};
