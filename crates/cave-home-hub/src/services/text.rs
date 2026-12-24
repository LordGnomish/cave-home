// SPDX-License-Identifier: Apache-2.0
//! `text.set_value` with a `value` of `min` to `max` characters, which are 0 and
//! 255 for one that does not say, and of the form of its `pattern`, a regular
//! expression (`components/text/services.py`). More than 255 it never is,
//! because no state is longer.

use super::pattern::is_like;
use super::{Kind, Service};
use crate::service::Entity;
use crate::{Command, ControlError};
use serde_json::Value;

pub const TEXT: Kind = Kind {
    domain: "text",
    features: |_| 0,
    services: &[Service {
        name: "set_value",
        takes: &[&["value"]],
        needs: &[],
        read: |fields| {
            let text = fields.need("value")?.text()?;
            Ok(Box::new(move |device| {
                fits(device, &text)?;
                Ok(Command::Text(text.clone()))
            }))
        },
    }],
};

/// An error unless `device` can take `text`, which it does not say: it may be a
/// password.
fn fits(device: &Entity, text: &str) -> Result<(), ControlError> {
    let limit = |name, usual| device.number(name).unwrap_or(usual);
    let (least, most) = (limit("min", 0.0), limit("max", 255.0).min(255.0));
    let length = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
    let pattern = device.state.attributes.get("pattern");
    let pattern = pattern.and_then(Value::as_str);
    let why = if !(least..=most).contains(&f64::from(length)) {
        format!("the device takes {least} to {most} characters for `value`")
    } else if let Some(pattern) = pattern {
        match is_like(pattern, text) {
            Some(true) => return Ok(()),
            Some(false) => format!("the device takes a text of the form `{pattern}` for `value`"),
            None => "the `pattern` of the device cannot be read, so nobody can tell whether the \
                     text fits"
                .to_owned(),
        }
    } else {
        return Ok(());
    };
    Err(ControlError::Unsuitable(why))
}
