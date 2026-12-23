// SPDX-License-Identifier: Apache-2.0
//! Locks of doors: Door Lock (ZCL revision 8, 7.3).

use cave_home_hub::command::Lock;
use cave_home_hub::{Attributes, BoxFuture, Command, Control, ControlError};
use serde_json::json;

use super::entities::Values;
use super::lights::refused;
use crate::mesh::{DoorLock, Eui64, LOCK, LOCK_STATE, Mesh};
use crate::zcl::data_type::AttributeValue;

const LOCK_DOOR: u8 = 0x00;
const UNLOCK_DOOR: u8 = 0x01;

/// What a code looks like that is typed at a door.
const CODE: &str = r"^\d+$";

/// The state of a lock. One that is not fully locked is not locked (Table 7-9).
pub fn state(lock: DoorLock, value: &Values<'_>) -> (String, Attributes) {
    let state = match value(LOCK, LOCK_STATE).and_then(AttributeValue::as_u64) {
        Some(1) => "locked",
        Some(0 | 2) => "unlocked",
        _ => "unknown",
    };
    let mut attributes = Attributes::new();
    if lock.needs_code {
        attributes.insert("code_format".to_owned(), json!(CODE));
    }
    (state.to_owned(), attributes)
}

/// The way to a lock.
pub struct Door {
    pub mesh: Mesh,
    pub address: Eui64,
    pub endpoint: u8,
}

impl Control for Door {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let (command, code) = match command {
                Command::Lock(Lock::Lock, code) => (LOCK_DOOR, code),
                Command::Lock(Lock::Unlock, code) => (UNLOCK_DOOR, code),
                _ => return Err(ControlError::NotSupported),
            };
            let code = code.as_ref().map_or("", |code| code.as_str());
            // A text with its length in front (7.3.2.15.1).
            let length = u8::try_from(code.len()).map_err(|_| ControlError::NotSupported)?;
            let mut payload = vec![length];
            payload.extend_from_slice(code.as_bytes());
            let sent = self
                .mesh
                .command(self.address, self.endpoint, LOCK, command, &payload)
                .await;
            sent.map_err(refused)
        })
    }
}
