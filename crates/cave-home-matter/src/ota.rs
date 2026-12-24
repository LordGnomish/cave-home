// SPDX-License-Identifier: Apache-2.0
// Portions of connectedhomeip (Apache-2.0): copyright 2020-2024 Project CHIP Authors, 2013-2018 Nest Labs, Inc., 2019 Google LLC
//! OTA Requestor cluster client.
//!
//! # Upstream: project-chip/connectedhomeip@5bb5c9e2:src/app/clusters/ota-requestor/DefaultOTARequestor.cpp
//!
//! Phase 1 ports the requestor state machine: `QueryImage` ->
//! `ApplyUpdate` -> Notify. The BDX bulk transfer that fetches the
//! image bytes is `[[unmapped]] phase-1b`.

use std::collections::BTreeMap;

use parking_lot::Mutex;

use crate::error::{MatterError, Result};
use crate::fabric::NodeId;

/// OTA Requestor lifecycle states.
///
/// # Upstream: `src/app/clusters/ota-requestor/OTARequestorInterface.h::OTAUpdateStateEnum`
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OtaState {
    Unknown,
    Idle,
    Querying,
    Delayed,
    Downloading,
    Applying,
    DelayedOnApply,
    RollingBack,
    DelayedOnUserConsent,
}

/// Per-target requestor record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OtaTarget {
    pub node_id: NodeId,
    pub state: OtaState,
    pub current_version: u32,
    pub available_version: Option<u32>,
    pub last_query_count: u32,
    pub last_apply_count: u32,
}

/// OTA Requestor cluster client.
///
/// # Upstream: `src/app/clusters/ota-requestor/DefaultOTARequestor.cpp::DefaultOTARequestor`
#[derive(Debug, Default)]
pub struct OtaRequestor {
    state: Mutex<BTreeMap<NodeId, OtaTarget>>,
}

impl OtaRequestor {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a target (paired Matter device) with its current firmware
    /// version.
    pub fn register(&self, node_id: NodeId, current_version: u32) {
        self.state.lock().insert(
            node_id,
            OtaTarget {
                node_id,
                state: OtaState::Idle,
                current_version,
                available_version: None,
                last_query_count: 0,
                last_apply_count: 0,
            },
        );
    }

    /// Trigger an immediate `QueryImage` on the device.
    ///
    /// # Upstream: `src/app/clusters/ota-requestor/DefaultOTARequestor.cpp::TriggerImmediateQuery`
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if `node_id` is not registered,
    /// [`MatterError::IncorrectState`] unless the target is idle, delayed or in
    /// the unknown state.
    pub fn trigger_immediate_query(&self, node_id: NodeId) -> Result<OtaTarget> {
        let mut s = self.state.lock();
        let t = s
            .get_mut(&node_id)
            .ok_or_else(|| MatterError::NotFound(format!("ota target {node_id:?}")))?;
        if !matches!(
            t.state,
            OtaState::Idle | OtaState::Delayed | OtaState::Unknown
        ) {
            return Err(MatterError::IncorrectState(format!(
                "cannot query in state {:?}",
                t.state
            )));
        }
        t.state = OtaState::Querying;
        t.last_query_count = t.last_query_count.saturating_add(1);
        let snapshot = t.clone();
        drop(s);
        Ok(snapshot)
    }

    /// Record the device's `QueryImageResponse` — feeds `available_version`.
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if `node_id` is not registered.
    pub fn record_query_response(&self, node_id: NodeId, version: u32) -> Result<()> {
        let mut s = self.state.lock();
        let t = s
            .get_mut(&node_id)
            .ok_or_else(|| MatterError::NotFound(format!("ota target {node_id:?}")))?;
        if version <= t.current_version {
            t.state = OtaState::Idle;
            t.available_version = None;
            return Ok(());
        }
        t.state = OtaState::Downloading;
        t.available_version = Some(version);
        drop(s);
        Ok(())
    }

    /// Apply the previously-downloaded update.
    ///
    /// # Upstream: `src/app/clusters/ota-requestor/DefaultOTARequestor.cpp::ApplyUpdate`
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if `node_id` is not registered,
    /// [`MatterError::IncorrectState`] unless the target is downloading an
    /// available version.
    pub fn apply_update(&self, node_id: NodeId) -> Result<OtaTarget> {
        let mut s = self.state.lock();
        let t = s
            .get_mut(&node_id)
            .ok_or_else(|| MatterError::NotFound(format!("ota target {node_id:?}")))?;
        if !matches!(t.state, OtaState::Downloading) {
            return Err(MatterError::IncorrectState(format!(
                "cannot apply from {:?}",
                t.state
            )));
        }
        let Some(target_version) = t.available_version else {
            return Err(MatterError::IncorrectState(
                "no available version recorded".into(),
            ));
        };
        t.state = OtaState::Applying;
        t.last_apply_count = t.last_apply_count.saturating_add(1);
        t.current_version = target_version;
        t.available_version = None;
        let snapshot = t.clone();
        drop(s);
        Ok(snapshot)
    }

    /// `NotifyUpdateApplied` — transitions back to Idle.
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if `node_id` is not registered.
    pub fn notify_update_applied(&self, node_id: NodeId) -> Result<()> {
        let mut s = self.state.lock();
        let t = s
            .get_mut(&node_id)
            .ok_or_else(|| MatterError::NotFound(format!("ota target {node_id:?}")))?;
        t.state = OtaState::Idle;
        drop(s);
        Ok(())
    }

    /// Snapshot of a target.
    pub fn target(&self, node_id: NodeId) -> Option<OtaTarget> {
        self.state.lock().get(&node_id).cloned()
    }

    /// Snapshot of all targets — used by the Portal admin page.
    pub fn iter_targets(&self) -> Vec<OtaTarget> {
        self.state.lock().values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    /// # Upstream: `src/app/tests/TestDefaultOTARequestor.cpp::TestQueryImage`
    #[test]
    fn trigger_immediate_query_records_attempt() -> TestResult {
        let r = OtaRequestor::new();
        r.register(NodeId(1), 1);
        let target = r.trigger_immediate_query(NodeId(1))?;
        assert_eq!(target.state, OtaState::Querying);
        assert_eq!(target.last_query_count, 1);
        Ok(())
    }

    /// # Upstream: `src/app/tests/TestDefaultOTARequestor.cpp::TestApplyUpdate`
    #[test]
    fn apply_update_transitions_state() -> TestResult {
        let r = OtaRequestor::new();
        r.register(NodeId(1), 1);
        r.trigger_immediate_query(NodeId(1))?;
        r.record_query_response(NodeId(1), 2)?;
        let after_apply = r.apply_update(NodeId(1))?;
        assert_eq!(after_apply.state, OtaState::Applying);
        assert_eq!(after_apply.current_version, 2);
        assert_eq!(after_apply.last_apply_count, 1);
        r.notify_update_applied(NodeId(1))?;
        let final_state = r.target(NodeId(1)).ok_or("target")?;
        assert_eq!(final_state.state, OtaState::Idle);
        assert_eq!(final_state.current_version, 2);
        Ok(())
    }

    #[test]
    fn query_response_lower_version_does_not_download() -> TestResult {
        let r = OtaRequestor::new();
        r.register(NodeId(1), 5);
        r.trigger_immediate_query(NodeId(1))?;
        r.record_query_response(NodeId(1), 4)?;
        let target = r.target(NodeId(1)).ok_or("target")?;
        assert_eq!(target.state, OtaState::Idle);
        assert!(target.available_version.is_none());
        Ok(())
    }

    #[test]
    fn apply_without_download_errors() {
        let r = OtaRequestor::new();
        r.register(NodeId(1), 1);
        assert!(r.apply_update(NodeId(1)).is_err());
    }

    #[test]
    fn unknown_target_errors() {
        let r = OtaRequestor::new();
        assert!(r.trigger_immediate_query(NodeId(99)).is_err());
    }

    // --- Pinning tests: state snapshots, error variants and texts -----------

    #[test]
    fn pin_unknown_target_error_texts() -> TestResult {
        let r = OtaRequestor::new();
        let want = "ota target NodeId(7)";
        let Err(MatterError::NotFound(msg)) = r.trigger_immediate_query(NodeId(7)) else {
            return Err("an unknown target was queried".into());
        };
        assert_eq!(msg, want);
        let Err(MatterError::NotFound(msg)) = r.record_query_response(NodeId(7), 1) else {
            return Err("a response for an unknown target was recorded".into());
        };
        assert_eq!(msg, want);
        let Err(MatterError::NotFound(msg)) = r.apply_update(NodeId(7)) else {
            return Err("an unknown target was updated".into());
        };
        assert_eq!(msg, want);
        let Err(MatterError::NotFound(msg)) = r.notify_update_applied(NodeId(7)) else {
            return Err("an unknown target was notified".into());
        };
        assert_eq!(msg, want);
        Ok(())
    }

    #[test]
    fn pin_state_machine_snapshots_and_state_error_texts() -> TestResult {
        let r = OtaRequestor::new();
        r.register(NodeId(1), 5);
        let queried = r.trigger_immediate_query(NodeId(1))?;
        assert_eq!(
            queried,
            OtaTarget {
                node_id: NodeId(1),
                state: OtaState::Querying,
                current_version: 5,
                available_version: None,
                last_query_count: 1,
                last_apply_count: 0,
            }
        );
        assert_eq!(r.target(NodeId(1)), Some(queried));
        let Err(MatterError::IncorrectState(msg)) = r.trigger_immediate_query(NodeId(1)) else {
            return Err("a second query was accepted while querying".into());
        };
        assert_eq!(msg, "cannot query in state Querying");

        // The same version is not an update.
        r.record_query_response(NodeId(1), 5)?;
        assert_eq!(
            r.target(NodeId(1)).map(|t| (t.state, t.available_version)),
            Some((OtaState::Idle, None))
        );
        let Err(MatterError::IncorrectState(msg)) = r.apply_update(NodeId(1)) else {
            return Err("an update was applied without a download".into());
        };
        assert_eq!(msg, "cannot apply from Idle");

        r.record_query_response(NodeId(1), 6)?;
        assert_eq!(
            r.target(NodeId(1)).map(|t| (t.state, t.available_version)),
            Some((OtaState::Downloading, Some(6)))
        );
        let applied = r.apply_update(NodeId(1))?;
        assert_eq!(
            applied,
            OtaTarget {
                node_id: NodeId(1),
                state: OtaState::Applying,
                current_version: 6,
                available_version: None,
                last_query_count: 1,
                last_apply_count: 1,
            }
        );
        assert_eq!(r.target(NodeId(1)), Some(applied));
        r.notify_update_applied(NodeId(1))?;
        assert_eq!(r.target(NodeId(1)).map(|t| t.state), Some(OtaState::Idle));
        assert_eq!(r.iter_targets().len(), 1);
        Ok(())
    }
}
