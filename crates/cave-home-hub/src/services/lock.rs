// SPDX-License-Identifier: Apache-2.0
//! `lock.lock`, `unlock` and `open`, each with the `code` that somebody has
//! typed (`components/lock/services.py`).
//!
//! A lock that wants a code says with `code_format`, a regular expression, what
//! it looks like. A call without one that fits is an error. Home Assistant can
//! keep a code for a lock and add it by itself; this home keeps none.

use super::{Choose, Kind, Service};
use crate::command::{Code, Lock};
use crate::feature::lock::OPEN;
use crate::service::{Entity, Field, Fields};
use crate::{Command, ControlError};
use serde_json::Value;

pub const LOCK: Kind = Kind {
    domain: "lock",
    features: |_| 0,
    services: &[
        with_code("lock", &[], |fields| read(Lock::Lock, fields)),
        with_code("unlock", &[], |fields| read(Lock::Unlock, fields)),
        with_code("open", &[OPEN], |fields| read(Lock::Open, fields)),
    ],
};

const fn with_code(
    name: &'static str,
    needs: &'static [u32],
    read: fn(Fields<'_>) -> Result<Choose, String>,
) -> Service {
    Service {
        name,
        takes: &[&["code"]],
        needs,
        read,
    }
}

fn read(lock: Lock, fields: Fields<'_>) -> Result<Choose, String> {
    let code = fields.get("code").map(Field::text);
    let code = code.transpose()?.unwrap_or_default();
    Ok(Box::new(move |device| {
        fits(device, &code)?;
        let code = Some(code.clone()).filter(|code| !code.is_empty());
        Ok(Command::Lock(lock, code.map(Code::new)))
    }))
}

/// `LockEntity.add_default_code`: an error unless `code` is what the lock
/// wants. The error says neither what was typed nor what the lock takes: that is
/// between the two.
fn fits(device: &Entity, code: &str) -> Result<(), ControlError> {
    let format = device.state.attributes.get("code_format");
    let Some(format) = format.and_then(Value::as_str) else {
        return Ok(());
    };
    let why = match Code::suits(format, code) {
        Some(true) => return Ok(()),
        Some(false) => Code::UNSUITABLE,
        None => Code::UNREADABLE_FORMAT,
    };
    Err(ControlError::Unsuitable(why.to_owned()))
}
