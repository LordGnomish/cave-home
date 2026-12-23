// SPDX-License-Identifier: Apache-2.0
//! Locks (`components/esphome/lock.py`, `components/lock/__init__.py`).

use super::{Message, assumed, set};
use crate::messages::{ListEntitiesLockResponse, LockCommandRequest, LockStateResponse, Numbered};
use cave_home_hub::command::{Code, Lock};
use cave_home_hub::feature::lock::OPEN;
use cave_home_hub::{Attributes, ControlError};
use serde_json::json;

pub fn shown(
    listed: &ListEntitiesLockResponse,
    state: Option<&LockStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    let features = if listed.supports_open { OPEN } else { 0 };
    set(attributes, "supported_features", json!(features));
    assumed(attributes, listed.assumed_state);
    if listed.requires_code {
        set(attributes, "code_format", json!(listed.code_format));
    }
    let state = match state?.state {
        1 => "locked",
        // A door that opens or is open is unlocked too.
        2 | 6 | 7 => "unlocked",
        3 => "jammed",
        4 => "locking",
        5 => "unlocking",
        _ => return None,
    };
    Some(state.to_owned())
}

pub fn message(
    listed: &ListEntitiesLockResponse,
    command: Lock,
    code: Option<&Code>,
) -> Result<Message, ControlError> {
    // The home compares a code with the form the lock has said, and that can
    // be one that fits nothing at all.
    if listed.requires_code && code.is_none() {
        let why = "the device needs its code";
        return Err(ControlError::Unsuitable(why.to_owned()));
    }
    let command = LockCommandRequest {
        key: listed.key,
        command: match command {
            Lock::Unlock => 0,
            Lock::Lock => 1,
            Lock::Open => 2,
        },
        has_code: code.is_some(),
        code: code.map_or_else(String::new, |code| code.as_str().to_owned()),
        device_id: listed.device_id,
    };
    Ok(command.body())
}
