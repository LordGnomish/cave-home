// SPDX-License-Identifier: Apache-2.0
//! `select.select_option` with an `option`, and the first, the last, the next
//! and the previous one (`components/select/__init__.py`).
//!
//! After the last one comes the first, unless `cycle` is `false`.

use super::fields::{Fields, text};
use super::{Entity, Kind, Service, plain};
use crate::Command;
use serde_json::Value;

pub const SELECT: Kind = Kind {
    domain: "select",
    features: |_| 0,
    services: &[
        Service {
            name: "select_option",
            takes: &[&["option"]],
            needs: &[],
            read: |fields| {
                let option = text("option", fields.need("option")?)?;
                Ok(Box::new(move |device| {
                    let option = device.one_of("options", "option", &option)?;
                    Ok(Command::Select(option))
                }))
            },
        },
        plain("select_first", &[], |_| {
            Ok(Box::new(|device| pick(device, |_, _| 0)))
        }),
        plain("select_last", &[], |_| {
            Ok(Box::new(|device| pick(device, |_, last| last)))
        }),
        Service {
            name: "select_next",
            takes: &[&["cycle"]],
            needs: &[],
            read: |fields| {
                let cycles = cycles(fields)?;
                Ok(Box::new(move |device| {
                    pick(device, |now, last| match now {
                        None => 0,
                        Some(now) if now < last => now + 1,
                        Some(_) if cycles => 0,
                        Some(_) => last,
                    })
                }))
            },
        },
        Service {
            name: "select_previous",
            takes: &[&["cycle"]],
            needs: &[],
            read: |fields| {
                let cycles = cycles(fields)?;
                Ok(Box::new(move |device| {
                    pick(device, |now, last| match now {
                        None => last,
                        Some(0) if cycles => last,
                        Some(now) => now.saturating_sub(1),
                    })
                }))
            },
        },
    ],
};

/// Whether the last option is followed by the first one.
fn cycles(fields: Fields<'_>) -> Result<bool, String> {
    match fields.get("cycle") {
        None => Ok(true),
        Some(Value::Bool(cycles)) => Ok(*cycles),
        Some(_) => Err("takes `true` or `false` for `cycle`".to_owned()),
    }
}

/// The option of `device` at the place that `of` finds from the place of the
/// one it has now, if that is known, and from the last place.
fn pick(device: &Entity, of: impl Fn(Option<usize>, usize) -> usize) -> Result<Command, String> {
    let options = device.words("options");
    let now = options.iter().position(|option| device.is(option));
    let last = options.len().checked_sub(1);
    let option = last.and_then(|last| options.get(of(now, last)));
    let option = option.ok_or("the device has no `options`")?;
    Ok(Command::Select((*option).to_owned()))
}
