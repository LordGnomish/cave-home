// SPDX-License-Identifier: Apache-2.0
// Portions of connectedhomeip (Apache-2.0): copyright 2020-2024 Project CHIP Authors, 2013-2018 Nest Labs, Inc., 2019 Google LLC
//! Fabric (household) table.
//!
//! # Upstream: project-chip/connectedhomeip@5bb5c9e2:src/credentials/FabricTable.cpp
//!
//! Hand-port of the `FabricTable` + `FabricInfo` + pending-commit
//! machinery. In Matter, a **fabric** is the set of devices an admin
//! commissioner has paired together — cave-home calls this a
//! **"Hane"** ("household") in user-facing UI per ADR-007.
//!
//! Phase 1 stores fabrics in process-local memory; the persistent
//! key/value store binding lands in Phase 1b (`KvsBackend` trait).

use std::collections::BTreeMap;

use parking_lot::Mutex;

use crate::error::{MatterError, Result};

/// 64-bit Matter Fabric ID.
///
/// # Upstream: `src/lib/core/DataModelTypes.h::FabricId`
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct FabricId(pub u64);

/// 64-bit Matter Node ID.
///
/// # Upstream: `src/lib/core/DataModelTypes.h::NodeId`
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NodeId(pub u64);

/// Per-fabric index used everywhere in the chip stack to dereference a
/// specific household record.
///
/// # Upstream: `src/lib/core/DataModelTypes.h::FabricIndex`
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct FabricIndex(pub u8);

/// `FabricInfo` subset used by Phase 1.
///
/// # Upstream: `src/credentials/FabricTable.h::FabricInfo`
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FabricInfo {
    pub index: FabricIndex,
    pub fabric_id: FabricId,
    pub node_id: NodeId,
    pub vendor_id: u16,
    pub fabric_label: String,
    pub root_ca_public_key: [u8; 32],
    pub icac_public_key: Option<[u8; 32]>,
    pub noc_public_key: [u8; 32],
}

impl FabricInfo {
    /// Validate cross-field consistency.
    ///
    /// # Errors
    /// [`MatterError::Fabric`] if the fabric id or the node id is 0, or the root
    /// CA public key is all zeros.
    pub fn validate(&self) -> Result<()> {
        if self.fabric_id.0 == 0 {
            return Err(MatterError::Fabric("fabric id must not be 0".into()));
        }
        if self.node_id.0 == 0 {
            return Err(MatterError::Fabric("node id must not be 0".into()));
        }
        if self.root_ca_public_key == [0u8; 32] {
            return Err(MatterError::Fabric("root CA public key zero".into()));
        }
        Ok(())
    }
}

/// `FabricTable` — pending + committed fabrics.
///
/// # Upstream: `src/credentials/FabricTable.cpp::FabricTable`
#[derive(Debug, Default)]
pub struct FabricTable {
    state: Mutex<FabricTableState>,
}

#[derive(Debug, Default)]
struct FabricTableState {
    committed: BTreeMap<FabricIndex, FabricInfo>,
    pending: Option<FabricInfo>,
    next_index: u8,
}

impl FabricTable {
    /// Construct an empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Stage a new fabric for commit. Equivalent to upstream's
    /// `AddNewPendingFabric` step in NOC processing.
    ///
    /// # Upstream: `src/credentials/FabricTable.cpp::FabricTable::AddNewPendingFabric`
    ///
    /// # Errors
    /// Whatever [`FabricInfo::validate`] reports, [`MatterError::IncorrectState`]
    /// if another fabric is pending, [`MatterError::AlreadyExists`] if a
    /// committed fabric has the same fabric id and node id.
    pub fn add_pending(&self, mut fabric: FabricInfo) -> Result<FabricIndex> {
        fabric.validate()?;
        let mut s = self.state.lock();
        if s.pending.is_some() {
            return Err(MatterError::IncorrectState(
                "another fabric is already pending".into(),
            ));
        }
        if s.committed
            .values()
            .any(|f| f.fabric_id == fabric.fabric_id && f.node_id == fabric.node_id)
        {
            return Err(MatterError::AlreadyExists(format!(
                "fabric {:?} node {:?} already committed",
                fabric.fabric_id, fabric.node_id
            )));
        }
        s.next_index = s.next_index.saturating_add(1);
        if s.next_index == 0 {
            // FabricIndex = 0 is reserved per chip.
            s.next_index = 1;
        }
        fabric.index = FabricIndex(s.next_index);
        let idx = fabric.index;
        s.pending = Some(fabric);
        drop(s);
        Ok(idx)
    }

    /// Promote the pending fabric to committed.
    ///
    /// # Upstream: `src/credentials/FabricTable.cpp::FabricTable::CommitPendingFabricData`
    ///
    /// # Errors
    /// [`MatterError::IncorrectState`] if no fabric is pending.
    pub fn commit_pending(&self) -> Result<FabricIndex> {
        let mut s = self.state.lock();
        let fabric = s.pending.take().ok_or_else(|| {
            MatterError::IncorrectState("no fabric pending; cannot commit".into())
        })?;
        let idx = fabric.index;
        s.committed.insert(idx, fabric);
        drop(s);
        Ok(idx)
    }

    /// Abort the pending fabric without committing.
    ///
    /// # Upstream: `src/credentials/FabricTable.cpp::FabricTable::RevertPendingFabricData`
    pub fn revert_pending(&self) {
        let mut s = self.state.lock();
        s.pending = None;
    }

    /// Delete a committed fabric.
    ///
    /// # Upstream: `src/credentials/FabricTable.cpp::FabricTable::Delete`
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if no committed fabric has `index`.
    pub fn delete_fabric(&self, index: FabricIndex) -> Result<FabricInfo> {
        let mut s = self.state.lock();
        s.committed
            .remove(&index)
            .ok_or_else(|| MatterError::NotFound(format!("fabric index {index:?}")))
    }

    /// Lookup a fabric by index.
    pub fn get(&self, index: FabricIndex) -> Option<FabricInfo> {
        self.state.lock().committed.get(&index).cloned()
    }

    /// Iterate over committed fabrics, in index order.
    ///
    /// The iterator owns a snapshot taken under the lock: fabrics committed
    /// or deleted afterwards do not show up in it.
    ///
    /// # Upstream: `src/credentials/FabricTable.cpp::FabricTable::FabricIterator`
    pub fn iter(&self) -> std::vec::IntoIter<FabricInfo> {
        self.snapshot().into_iter()
    }

    /// The committed fabrics as they are now, in index order.
    fn snapshot(&self) -> Vec<FabricInfo> {
        self.state.lock().committed.values().cloned().collect()
    }

    /// Number of committed fabrics.
    pub fn len(&self) -> usize {
        self.state.lock().committed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl IntoIterator for &FabricTable {
    type Item = FabricInfo;
    type IntoIter = std::vec::IntoIter<FabricInfo>;

    /// Same snapshot as [`FabricTable::iter`].
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    fn sample(fabric: u64, node: u64) -> FabricInfo {
        FabricInfo {
            index: FabricIndex(0),
            fabric_id: FabricId(fabric),
            node_id: NodeId(node),
            vendor_id: 0xFFF1,
            fabric_label: format!("Hane-{fabric}"),
            root_ca_public_key: [1; 32],
            icac_public_key: None,
            noc_public_key: [2; 32],
        }
    }

    /// # Upstream: `src/credentials/tests/TestFabricTable.cpp::TestAddNocRoot`
    #[test]
    fn add_pending_then_commit_persists_fabric() -> TestResult {
        let table = FabricTable::new();
        let idx = table.add_pending(sample(1, 0x1000_0000_0000_0001))?;
        assert_eq!(idx.0, 1, "first fabric index should be 1");
        assert_eq!(table.len(), 0, "still 0 until commit");
        let committed = table.commit_pending()?;
        assert_eq!(committed, idx);
        assert_eq!(table.len(), 1);
        let got = table.get(idx).ok_or("get")?;
        assert_eq!(got.fabric_id, FabricId(1));
        Ok(())
    }

    /// # Upstream: `src/credentials/tests/TestFabricTable.cpp::TestDelete`
    #[test]
    fn delete_fabric_removes_entry() -> TestResult {
        let table = FabricTable::new();
        table.add_pending(sample(1, 0x1000_0000_0000_0001))?;
        let idx = table.commit_pending()?;
        let removed = table.delete_fabric(idx)?;
        assert_eq!(removed.fabric_id, FabricId(1));
        assert_eq!(table.len(), 0);
        assert!(table.delete_fabric(idx).is_err(), "double-delete must fail");
        Ok(())
    }

    /// # Upstream: `src/credentials/tests/TestFabricTable.cpp::TestIterator`
    #[test]
    fn iterator_visits_committed_fabrics() -> TestResult {
        let table = FabricTable::new();
        for (f, n) in [(1u64, 0x10u64), (2, 0x20), (3, 0x30)] {
            table.add_pending(sample(f, n))?;
            table.commit_pending()?;
        }
        let fabrics = table.iter();
        assert_eq!(fabrics.len(), 3);
        let mut ids: Vec<u64> = fabrics.map(|f| f.fabric_id.0).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![1, 2, 3]);
        Ok(())
    }

    #[test]
    fn add_pending_rejects_zero_fabric() {
        let table = FabricTable::new();
        let mut bad = sample(0, 1);
        bad.fabric_id = FabricId(0);
        assert!(table.add_pending(bad).is_err());
    }

    #[test]
    fn add_pending_rejects_duplicate_after_commit() -> TestResult {
        let table = FabricTable::new();
        table.add_pending(sample(1, 1))?;
        table.commit_pending()?;
        assert!(table.add_pending(sample(1, 1)).is_err());
        Ok(())
    }

    #[test]
    fn revert_pending_drops_pending() -> TestResult {
        let table = FabricTable::new();
        table.add_pending(sample(1, 1))?;
        table.revert_pending();
        // Now we can add another.
        table.add_pending(sample(2, 2))?;
        Ok(())
    }

    #[test]
    fn add_pending_rejects_concurrent_pending() -> TestResult {
        let table = FabricTable::new();
        table.add_pending(sample(1, 1))?;
        assert!(table.add_pending(sample(2, 2)).is_err());
        Ok(())
    }

    // --- Pinning tests: index allocation, iteration order, error texts -------

    #[test]
    fn pin_indices_are_sequential_and_not_reused_after_a_revert() -> TestResult {
        let table = FabricTable::new();
        assert_eq!(table.add_pending(sample(1, 1))?, FabricIndex(1));
        table.revert_pending();
        assert_eq!(table.add_pending(sample(2, 2))?, FabricIndex(2));
        assert_eq!(table.commit_pending()?, FabricIndex(2));
        assert_eq!(table.add_pending(sample(3, 3))?, FabricIndex(3));
        assert_eq!(table.commit_pending()?, FabricIndex(3));
        // Iteration is in index order.
        let mut seen = Vec::new();
        for fabric in &table {
            seen.push((fabric.index, fabric.fabric_id));
        }
        assert_eq!(
            seen,
            vec![(FabricIndex(2), FabricId(2)), (FabricIndex(3), FabricId(3))]
        );
        assert_eq!(table.get(FabricIndex(1)), None);
        assert_eq!(
            table.get(FabricIndex(2)).map(|f| f.node_id),
            Some(NodeId(2))
        );
        assert_eq!(table.len(), 2);
        assert!(!table.is_empty());
        Ok(())
    }

    /// Pins what the allocator does today, not what it should do: the index
    /// counter saturates at 255, so the 256th fabric is handed index 255 again
    /// and its commit replaces the row that was there.
    #[test]
    fn pin_index_allocation_saturates_at_255() -> TestResult {
        let table = FabricTable::new();
        for n in 1..=255 {
            table.add_pending(sample(n, n))?;
            table.commit_pending()?;
        }
        assert_eq!(table.len(), 255);
        assert_eq!(
            table.get(FabricIndex(255)).map(|f| f.fabric_id),
            Some(FabricId(255))
        );
        assert_eq!(table.add_pending(sample(256, 256))?, FabricIndex(255));
        assert_eq!(table.commit_pending()?, FabricIndex(255));
        assert_eq!(table.len(), 255);
        assert_eq!(
            table.get(FabricIndex(255)).map(|f| f.fabric_id),
            Some(FabricId(256))
        );
        Ok(())
    }

    #[test]
    fn pin_error_variants_and_texts() -> TestResult {
        let table = FabricTable::new();
        let Err(MatterError::IncorrectState(msg)) = table.commit_pending() else {
            return Err("a commit without a pending fabric succeeded".into());
        };
        assert_eq!(msg, "no fabric pending; cannot commit");
        table.add_pending(sample(1, 1))?;
        let Err(MatterError::IncorrectState(msg)) = table.add_pending(sample(2, 2)) else {
            return Err("a second pending fabric was accepted".into());
        };
        assert_eq!(msg, "another fabric is already pending");
        table.commit_pending()?;
        let Err(MatterError::AlreadyExists(msg)) = table.add_pending(sample(1, 1)) else {
            return Err("a duplicate fabric was accepted".into());
        };
        assert_eq!(msg, "fabric FabricId(1) node NodeId(1) already committed");
        let Err(MatterError::NotFound(msg)) = table.delete_fabric(FabricIndex(9)) else {
            return Err("a missing fabric was deleted".into());
        };
        assert_eq!(msg, "fabric index FabricIndex(9)");
        // Neither rejected attempt used up an index.
        assert_eq!(table.add_pending(sample(2, 2))?, FabricIndex(2));
        Ok(())
    }
}
