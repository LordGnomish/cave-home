// SPDX-License-Identifier: Apache-2.0
// Portions of connectedhomeip (Apache-2.0): copyright 2020-2024 Project CHIP Authors, 2013-2018 Nest Labs, Inc., 2019 Google LLC
//! `ColorControl` cluster (0x0300) client.
//!
//! # Upstream: project-chip/connectedhomeip@5bb5c9e2:src/app/clusters/color-control-server/color-control-server.cpp

use std::collections::BTreeMap;

use parking_lot::Mutex;

use crate::clusters::ClusterClient;
use crate::error::{MatterError, Result};
use crate::fabric::NodeId;

/// Matter cluster id.
pub const CLUSTER_ID: u32 = 0x0300;

/// Per-node color state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ColorState {
    pub hue: u8,
    pub saturation: u8,
    pub color_temp_mireds: u16,
}

/// `ColorControl` client.
#[derive(Debug, Default)]
pub struct ColorControlClient {
    state: Mutex<BTreeMap<NodeId, ColorState>>,
}

impl ColorControlClient {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Issue `MoveToHueAndSaturation`.
    ///
    /// # Upstream: `src/app/clusters/color-control-server/color-control-server.cpp::moveToHueAndSaturation`
    ///
    /// # Errors
    /// [`MatterError::InvalidArgument`] if `saturation` exceeds 254.
    pub fn move_to_hue_and_saturation(
        &self,
        node: NodeId,
        hue: u8,
        saturation: u8,
        _transition_time_ds: u16,
    ) -> Result<()> {
        if saturation > 254 {
            return Err(MatterError::InvalidArgument(format!(
                "saturation {saturation} > 254"
            )));
        }
        let mut s = self.state.lock();
        let entry = s.entry(node).or_default();
        entry.hue = hue;
        entry.saturation = saturation;
        drop(s);
        Ok(())
    }

    /// Issue `MoveToColorTemperature`.
    ///
    /// # Upstream: `src/app/clusters/color-control-server/color-control-server.cpp::moveToColorTemperature`
    ///
    /// # Errors
    /// [`MatterError::InvalidArgument`] if `mireds` is outside `1..=0xFFEF`.
    pub fn move_to_color_temperature(
        &self,
        node: NodeId,
        mireds: u16,
        _transition_time_ds: u16,
    ) -> Result<()> {
        // 1..0xFFEF inclusive per spec range.
        if !(1..=0xFFEF).contains(&mireds) {
            return Err(MatterError::InvalidArgument(format!(
                "color temperature mireds {mireds} out of range"
            )));
        }
        let mut s = self.state.lock();
        let entry = s.entry(node).or_default();
        entry.color_temp_mireds = mireds;
        drop(s);
        Ok(())
    }

    /// Read the cached color state.
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if no command has been issued for `node`.
    pub fn read_state(&self, node: NodeId) -> Result<ColorState> {
        self.state
            .lock()
            .get(&node)
            .copied()
            .ok_or_else(|| MatterError::NotFound(format!("color state for {node:?}")))
    }
}

impl ClusterClient for ColorControlClient {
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

    /// # Upstream: `src/app/tests/cluster-objects/TestColorControl.cpp::TestMoveToHueAndSaturation`
    #[test]
    fn move_to_hue_sat_records_target() -> TestResult {
        let c = ColorControlClient::new();
        let n = NodeId(1);
        c.move_to_hue_and_saturation(n, 120, 200, 0)?;
        let st = c.read_state(n)?;
        assert_eq!(st.hue, 120);
        assert_eq!(st.saturation, 200);
        Ok(())
    }

    #[test]
    fn move_to_color_temperature_records_target() -> TestResult {
        let c = ColorControlClient::new();
        let n = NodeId(1);
        c.move_to_color_temperature(n, 153, 0)?; // ~6500K
        let st = c.read_state(n)?;
        assert_eq!(st.color_temp_mireds, 153);
        Ok(())
    }

    #[test]
    fn move_to_color_temperature_rejects_zero() {
        let c = ColorControlClient::new();
        assert!(c.move_to_color_temperature(NodeId(1), 0, 0).is_err());
    }

    #[test]
    fn move_to_hue_sat_rejects_oversaturated() {
        let c = ColorControlClient::new();
        assert!(c.move_to_hue_and_saturation(NodeId(1), 0, 255, 0).is_err());
    }

    // --- Pinning tests: stored state, error variants and texts --------------

    #[test]
    fn pin_each_move_updates_only_its_own_attributes() -> TestResult {
        let c = ColorControlClient::new();
        let n = NodeId(1);
        c.move_to_hue_and_saturation(n, 255, 254, 0)?;
        c.move_to_color_temperature(n, 0xFFEF, 0)?;
        assert_eq!(
            c.read_state(n)?,
            ColorState {
                hue: 255,
                saturation: 254,
                color_temp_mireds: 0xFFEF,
            }
        );
        c.move_to_color_temperature(n, 1, 0)?;
        c.move_to_hue_and_saturation(n, 0, 0, 0)?;
        assert_eq!(
            c.read_state(n)?,
            ColorState {
                hue: 0,
                saturation: 0,
                color_temp_mireds: 1,
            }
        );
        Ok(())
    }

    #[test]
    fn pin_error_variants_and_texts() -> TestResult {
        let c = ColorControlClient::new();
        let Err(MatterError::InvalidArgument(msg)) =
            c.move_to_hue_and_saturation(NodeId(1), 0, 255, 0)
        else {
            return Err("saturation 255 was accepted".into());
        };
        assert_eq!(msg, "saturation 255 > 254");
        for mireds in [0, 0xFFF0, u16::MAX] {
            let Err(MatterError::InvalidArgument(msg)) =
                c.move_to_color_temperature(NodeId(1), mireds, 0)
            else {
                return Err(format!("{mireds} mireds was accepted").into());
            };
            assert_eq!(
                msg,
                format!("color temperature mireds {mireds} out of range")
            );
        }
        // A rejected command creates no state.
        let Err(MatterError::NotFound(msg)) = c.read_state(NodeId(1)) else {
            return Err("a rejected command left state behind".into());
        };
        assert_eq!(msg, "color state for NodeId(1)");
        Ok(())
    }
}
