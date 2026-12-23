// SPDX-License-Identifier: Apache-2.0
//! Locks (`components/esphome/lock.py`, `components/lock/__init__.py`).

use super::{Message, assumed, set};
use crate::adapter::line::Refusal;
use crate::adapter::wish::LockWish;
use crate::messages::{ListEntitiesLockResponse, LockCommandRequest, LockStateResponse, Numbered};
use cave_home_hub::Attributes;
use serde_json::json;

/// `LockEntityFeature.OPEN`
const OPEN: u8 = 1;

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
    wish: LockWish,
    code: Option<&str>,
) -> Result<Message, Refusal> {
    let command = match wish {
        LockWish::Unlock => 0,
        LockWish::Lock => 1,
        LockWish::Open if listed.supports_open => 2,
        LockWish::Open => return Err(Refusal::NotSupported),
    };
    if listed.requires_code && code.is_none_or(str::is_empty) {
        return Err(Refusal::Invalid("it needs its code".to_owned()));
    }
    let command = LockCommandRequest {
        key: listed.key,
        command,
        has_code: code.is_some(),
        code: code.unwrap_or_default().to_owned(),
        device_id: listed.device_id,
    };
    Ok(command.body())
}
