// SPDX-License-Identifier: Apache-2.0
//! `lock.lock`, `unlock` and `open`, each with the `code` that somebody has
//! typed (`components/lock/__init__.py`).
//!
//! A lock that wants a code says with `code_format`, a regular expression, what
//! it looks like. A call without one that fits is an error. Home Assistant can
//! keep a code for a lock and add it by itself; this home keeps none.

use super::{Choose, Kind, Service};
use crate::command::{Code, Lock};
use crate::feature::lock::OPEN;
use crate::service::{Entity, Field, Fields};
use crate::{Command, ControlError};
use regex::Regex;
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
/// wants. The error does not say what was typed.
fn fits(device: &Entity, code: &str) -> Result<(), ControlError> {
    let format = device.state.attributes.get("code_format");
    let Some(format) = format.and_then(Value::as_str) else {
        return Ok(());
    };
    // `re.match` of Python: from the beginning on, and not to the end.
    let why = match Regex::new(&format!("^(?:{format})")) {
        Ok(known) if known.is_match(code) => return Ok(()),
        Ok(_) => format!("the device needs a `code` of the form `{format}`"),
        Err(_) => "the `code_format` of the device cannot be read, so nobody can tell whether \
                   the code fits"
            .to_owned(),
    };
    Err(ControlError::Unsuitable(why))
}
