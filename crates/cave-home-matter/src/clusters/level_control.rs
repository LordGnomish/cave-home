// SPDX-License-Identifier: Apache-2.0
// Portions of connectedhomeip (Apache-2.0): copyright 2020-2024 Project CHIP Authors, 2013-2018 Nest Labs, Inc., 2019 Google LLC
//! `LevelControl` cluster (0x0008) client.
//!
//! # Upstream: project-chip/connectedhomeip@5bb5c9e2:src/app/clusters/level-control/level-control.cpp

use std::collections::BTreeMap;

use parking_lot::Mutex;

use crate::clusters::ClusterClient;
use crate::error::{MatterError, Result};
use crate::fabric::NodeId;

/// Matter cluster id.
pub const CLUSTER_ID: u32 = 0x0008;

/// Range checking constants from level-control.cpp.
pub const LEVEL_MIN: u8 = 0;
pub const LEVEL_MAX: u8 = 254;

/// `MoveToLevel` command client.
#[derive(Debug, Default)]
pub struct LevelControlClient {
    state: Mutex<BTreeMap<NodeId, u8>>,
}

impl LevelControlClient {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Issue `MoveToLevel`.
    ///
    /// # Upstream: `src/app/clusters/level-control/level-control.cpp::moveToLevelHandler`
    ///
    /// # Errors
    /// [`MatterError::InvalidArgument`] if `level` exceeds [`LEVEL_MAX`].
    pub fn move_to_level(&self, node: NodeId, level: u8, _transition_time_ds: u16) -> Result<()> {
        if level > LEVEL_MAX {
            return Err(MatterError::InvalidArgument(format!(
                "level {level} > {LEVEL_MAX}"
            )));
        }
        self.state.lock().insert(node, level);
        Ok(())
    }

    /// Read the cached level attribute.
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if no level has been commanded for `node`.
    pub fn read_level(&self, node: NodeId) -> Result<u8> {
        self.state
            .lock()
            .get(&node)
            .copied()
            .ok_or_else(|| MatterError::NotFound(format!("level for {node:?}")))
    }
}

impl ClusterClient for LevelControlClient {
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

    /// # Upstream: `src/app/tests/cluster-objects/TestLevelControl.cpp::TestMoveToLevel`
    #[test]
    fn move_to_level_records_target() -> TestResult {
        let c = LevelControlClient::new();
        let n = NodeId(1);
        c.move_to_level(n, 128, 5)?;
        assert_eq!(c.read_level(n)?, 128);
        Ok(())
    }

    #[test]
    fn move_to_level_rejects_out_of_range() -> TestResult {
        let c = LevelControlClient::new();
        let Err(err) = c.move_to_level(NodeId(1), 255, 0) else {
            return Err("must reject".into());
        };
        let MatterError::InvalidArgument(_) = err else {
            return Err(format!("unexpected error {err:?}").into());
        };
        Ok(())
    }

    // --- Pinning test: level bounds, error variants and texts ---------------

    #[test]
    fn pin_level_bounds_and_error_texts() -> TestResult {
        let c = LevelControlClient::new();
        c.move_to_level(NodeId(1), LEVEL_MAX, u16::MAX)?;
        assert_eq!(c.read_level(NodeId(1))?, 254);
        c.move_to_level(NodeId(1), LEVEL_MIN, 0)?;
        assert_eq!(c.read_level(NodeId(1))?, 0);
        let Err(MatterError::InvalidArgument(msg)) = c.move_to_level(NodeId(1), 255, 0) else {
            return Err("level 255 was accepted".into());
        };
        assert_eq!(msg, "level 255 > 254");
        // The rejected command left the level alone.
        assert_eq!(c.read_level(NodeId(1))?, 0);
        let Err(MatterError::NotFound(msg)) = c.read_level(NodeId(2)) else {
            return Err("an unknown node has a level".into());
        };
        assert_eq!(msg, "level for NodeId(2)");
        Ok(())
    }
}
