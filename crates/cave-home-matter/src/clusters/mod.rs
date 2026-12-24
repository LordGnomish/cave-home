// SPDX-License-Identifier: Apache-2.0
// Portions of connectedhomeip (Apache-2.0): copyright 2020-2024 Project CHIP Authors, 2013-2018 Nest Labs, Inc., 2019 Google LLC
//! What seven clusters would remember of a command. Nothing here reaches a
//! device: that is what [`crate::client`] and [`crate::home`] do.
//!
//! # Upstream: project-chip/connectedhomeip@5bb5c9e2:src/app/clusters/

pub mod color_control;
pub mod door_lock;
pub mod level_control;
pub mod network_commissioning;
pub mod on_off;
pub mod thermostat;
pub mod window_covering;

use crate::error::Result;
use crate::fabric::NodeId;

/// Common shape for all cluster clients.
///
/// # Upstream: `src/app/CommandSender.cpp::CommandSender` (operationally)
pub trait ClusterClient {
    /// Cluster ID — used by the dispatcher.
    fn cluster_id(&self) -> u32;
    /// Trigger a no-op refresh of the client's cached attribute state.
    ///
    /// # Errors
    /// An implementation may fail when it cannot refresh its cache; the
    /// clients in this crate never do.
    fn refresh(&self, node: NodeId) -> Result<()>;
}
