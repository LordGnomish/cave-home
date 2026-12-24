// SPDX-License-Identifier: Apache-2.0
// Portions of connectedhomeip (Apache-2.0): copyright 2020-2024 Project CHIP Authors, 2013-2018 Nest Labs, Inc., 2019 Google LLC
//! `DoorLock` cluster (0x0101) client.
//!
//! # Upstream: project-chip/connectedhomeip@5bb5c9e2:src/app/clusters/door-lock-server/door-lock-server.cpp

use std::collections::BTreeMap;

use parking_lot::Mutex;

use crate::clusters::ClusterClient;
use crate::error::{MatterError, Result};
use crate::fabric::NodeId;

/// Matter cluster id.
pub const CLUSTER_ID: u32 = 0x0101;

/// Door lock state.
///
/// # Upstream: `src/app/clusters/door-lock-server/door-lock-server.h::DlLockState`
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DoorLockState {
    NotFullyLocked,
    Locked,
    Unlocked,
}

/// `DoorLock` client.
#[derive(Debug, Default)]
pub struct DoorLockClient {
    state: Mutex<BTreeMap<NodeId, DoorLockState>>,
}

impl DoorLockClient {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `LockDoor` command.
    ///
    /// # Upstream: `src/app/clusters/door-lock-server/door-lock-server.cpp::lockDoor`
    ///
    /// # Errors
    /// [`MatterError::InvalidArgument`] if a PIN is given that is not 4 to 10
    /// ASCII digits.
    pub fn lock_door(&self, node: NodeId, pin: Option<&[u8]>) -> Result<DoorLockState> {
        Self::validate_pin(pin)?;
        self.state.lock().insert(node, DoorLockState::Locked);
        Ok(DoorLockState::Locked)
    }

    /// `UnlockDoor` command.
    ///
    /// # Upstream: `src/app/clusters/door-lock-server/door-lock-server.cpp::unlockDoor`
    ///
    /// # Errors
    /// [`MatterError::InvalidArgument`] if a PIN is given that is not 4 to 10
    /// ASCII digits.
    pub fn unlock_door(&self, node: NodeId, pin: Option<&[u8]>) -> Result<DoorLockState> {
        Self::validate_pin(pin)?;
        self.state.lock().insert(node, DoorLockState::Unlocked);
        Ok(DoorLockState::Unlocked)
    }

    /// Read the cached lock state.
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if no command or report has been seen for `node`.
    pub fn read_state(&self, node: NodeId) -> Result<DoorLockState> {
        self.state
            .lock()
            .get(&node)
            .copied()
            .ok_or_else(|| MatterError::NotFound(format!("door lock {node:?}")))
    }

    /// Manufacturer-side update.
    pub fn report_state(&self, node: NodeId, state: DoorLockState) {
        self.state.lock().insert(node, state);
    }

    fn validate_pin(pin: Option<&[u8]>) -> Result<()> {
        if let Some(p) = pin {
            if !(4..=10).contains(&p.len()) {
                return Err(MatterError::InvalidArgument(format!(
                    "PIN length {} not in [4,10]",
                    p.len()
                )));
            }
            if !p.iter().all(u8::is_ascii_digit) {
                return Err(MatterError::InvalidArgument(
                    "PIN must be ASCII digits".into(),
                ));
            }
        }
        Ok(())
    }
}

impl ClusterClient for DoorLockClient {
    fn cluster_id(&self) -> u32 {
        CLUSTER_ID
    }
    fn refresh(&self, _node: NodeId) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    /// # Upstream: `src/app/tests/cluster-objects/TestDoorLock.cpp::TestLockDoor`
    #[test]
    fn lock_door_transitions_state() -> TestResult {
        let c = DoorLockClient::new();
        let n = NodeId(1);
        assert_eq!(c.lock_door(n, None)?, DoorLockState::Locked);
        assert_eq!(c.read_state(n)?, DoorLockState::Locked);
        assert_eq!(c.unlock_door(n, None)?, DoorLockState::Unlocked);
        assert_eq!(c.read_state(n)?, DoorLockState::Unlocked);
        Ok(())
    }

    #[test]
    fn pin_validates_length() {
        let c = DoorLockClient::new();
        assert!(c.lock_door(NodeId(1), Some(b"123")).is_err());
        assert!(c.lock_door(NodeId(1), Some(b"12345678901")).is_err());
        assert!(c.lock_door(NodeId(1), Some(b"1234")).is_ok());
    }

    #[test]
    fn pin_validates_digits() {
        let c = DoorLockClient::new();
        assert!(c.lock_door(NodeId(1), Some(b"abcd")).is_err());
        assert!(c.lock_door(NodeId(1), Some(b"1234")).is_ok());
    }

    #[test]
    fn report_state_overrides_internal_view() -> TestResult {
        let c = DoorLockClient::new();
        let n = NodeId(7);
        c.report_state(n, DoorLockState::NotFullyLocked);
        assert_eq!(c.read_state(n)?, DoorLockState::NotFullyLocked);
        Ok(())
    }

    // --- Pinning test: PIN validation boundaries, error variants and texts --

    #[test]
    fn pin_pin_validation_boundaries_and_error_texts() -> TestResult {
        let c = DoorLockClient::new();
        let n = NodeId(1);
        let accepted: [&[u8]; 3] = [b"0000", b"9999999999", b"0123456789"];
        for pin in accepted {
            assert_eq!(c.lock_door(n, Some(pin))?, DoorLockState::Locked);
        }
        // `/` and `:` are the bytes on either side of the ASCII digits.
        let rejected: [(&[u8], &str); 7] = [
            (b"", "PIN length 0 not in [4,10]"),
            (b"123", "PIN length 3 not in [4,10]"),
            (b"12345678901", "PIN length 11 not in [4,10]"),
            (b"12a4", "PIN must be ASCII digits"),
            (b"123/", "PIN must be ASCII digits"),
            (b":234", "PIN must be ASCII digits"),
            (b"12\xb24", "PIN must be ASCII digits"),
        ];
        for (pin, want) in rejected {
            let Err(MatterError::InvalidArgument(msg)) = c.unlock_door(n, Some(pin)) else {
                return Err(format!("PIN {pin:?} was accepted").into());
            };
            assert_eq!(msg, want, "{pin:?}");
        }
        // A rejected command leaves the state alone.
        assert_eq!(c.read_state(n)?, DoorLockState::Locked);
        let Err(MatterError::NotFound(msg)) = c.read_state(NodeId(2)) else {
            return Err("an unknown lock has a state".into());
        };
        assert_eq!(msg, "door lock NodeId(2)");
        Ok(())
    }
}
