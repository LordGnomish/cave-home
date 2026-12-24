// SPDX-License-Identifier: Apache-2.0
// Portions of connectedhomeip (Apache-2.0): copyright 2020-2024 Project CHIP Authors, 2013-2018 Nest Labs, Inc., 2019 Google LLC
//! Thermostat cluster (0x0201) client.
//!
//! # Upstream: project-chip/connectedhomeip@5bb5c9e2:src/app/clusters/thermostat-server/thermostat-server.cpp

use std::collections::BTreeMap;

use parking_lot::Mutex;

use crate::clusters::ClusterClient;
use crate::error::{MatterError, Result};
use crate::fabric::NodeId;

/// Matter cluster id.
pub const CLUSTER_ID: u32 = 0x0201;

/// Mode argument for `SetpointRaiseLower`.
///
/// # Upstream: `src/app/clusters/thermostat-server/thermostat-server.h::SetpointRaiseLowerModeEnum`
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetpointMode {
    Heat,
    Cool,
    Both,
}

/// Per-node thermostat state.
///
/// Temperatures are stored as upstream's 0.01°C ticks (i16).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ThermostatState {
    pub heating_setpoint_centi_c: i16,
    pub cooling_setpoint_centi_c: i16,
    pub local_temperature_centi_c: i16,
}

/// Thermostat client.
#[derive(Debug)]
pub struct ThermostatClient {
    state: Mutex<BTreeMap<NodeId, ThermostatState>>,
    min_centi_c: i16,
    max_centi_c: i16,
}

impl Default for ThermostatClient {
    fn default() -> Self {
        Self {
            state: Mutex::new(BTreeMap::new()),
            // Reasonable household range: 7..35 C.
            min_centi_c: 700,
            max_centi_c: 3500,
        }
    }
}

impl ThermostatClient {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a thermostat node with initial setpoints.
    pub fn register(&self, node: NodeId, initial: ThermostatState) {
        self.state.lock().insert(node, initial);
    }

    /// `SetpointRaiseLower` — delta in 0.1°C.
    ///
    /// # Upstream: `src/app/clusters/thermostat-server/thermostat-server.cpp::setpointRaiseLower`
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if `node` is not registered.
    pub fn setpoint_raise_lower(
        &self,
        node: NodeId,
        mode: SetpointMode,
        delta_tenths_c: i8,
    ) -> Result<ThermostatState> {
        let mut s = self.state.lock();
        let entry = s
            .get_mut(&node)
            .ok_or_else(|| MatterError::NotFound(format!("thermostat {node:?}")))?;
        let delta_centi = i16::from(delta_tenths_c) * 10;
        if matches!(mode, SetpointMode::Heat | SetpointMode::Both) {
            entry.heating_setpoint_centi_c = clamp_setpoint(
                entry.heating_setpoint_centi_c.saturating_add(delta_centi),
                self.min_centi_c,
                self.max_centi_c,
            );
        }
        if matches!(mode, SetpointMode::Cool | SetpointMode::Both) {
            entry.cooling_setpoint_centi_c = clamp_setpoint(
                entry.cooling_setpoint_centi_c.saturating_add(delta_centi),
                self.min_centi_c,
                self.max_centi_c,
            );
        }
        let updated = *entry;
        drop(s);
        Ok(updated)
    }

    /// Read the cached state.
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if `node` is not registered.
    pub fn read_state(&self, node: NodeId) -> Result<ThermostatState> {
        self.state
            .lock()
            .get(&node)
            .copied()
            .ok_or_else(|| MatterError::NotFound(format!("thermostat {node:?}")))
    }

    /// Report a new local temperature reading from the device.
    ///
    /// # Errors
    /// [`MatterError::NotFound`] if `node` is not registered.
    pub fn record_local_temperature(&self, node: NodeId, centi_c: i16) -> Result<()> {
        let mut s = self.state.lock();
        let entry = s
            .get_mut(&node)
            .ok_or_else(|| MatterError::NotFound(format!("thermostat {node:?}")))?;
        entry.local_temperature_centi_c = centi_c;
        drop(s);
        Ok(())
    }
}

fn clamp_setpoint(v: i16, min: i16, max: i16) -> i16 {
    v.clamp(min, max)
}

impl ClusterClient for ThermostatClient {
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

    /// # Upstream: `src/app/tests/cluster-objects/TestThermostat.cpp::TestSetpointRaiseLower`
    #[test]
    fn setpoint_raise_lower_updates_setpoint() -> TestResult {
        let c = ThermostatClient::new();
        let n = NodeId(1);
        c.register(
            n,
            ThermostatState {
                heating_setpoint_centi_c: 2100,
                cooling_setpoint_centi_c: 2400,
                local_temperature_centi_c: 2050,
            },
        );
        let st = c.setpoint_raise_lower(n, SetpointMode::Heat, 5)?;
        assert_eq!(st.heating_setpoint_centi_c, 2150);
        assert_eq!(st.cooling_setpoint_centi_c, 2400);
        Ok(())
    }

    #[test]
    fn setpoint_clamps_to_household_range() -> TestResult {
        let c = ThermostatClient::new();
        let n = NodeId(1);
        c.register(
            n,
            ThermostatState {
                heating_setpoint_centi_c: 3400,
                cooling_setpoint_centi_c: 3500,
                local_temperature_centi_c: 0,
            },
        );
        let st = c.setpoint_raise_lower(n, SetpointMode::Both, 50)?;
        assert_eq!(st.heating_setpoint_centi_c, 3500);
        assert_eq!(st.cooling_setpoint_centi_c, 3500);
        Ok(())
    }

    #[test]
    fn unknown_node_errors() {
        let c = ThermostatClient::new();
        assert!(
            c.setpoint_raise_lower(NodeId(99), SetpointMode::Heat, 1)
                .is_err()
        );
    }

    #[test]
    fn record_local_temperature_round_trips() -> TestResult {
        let c = ThermostatClient::new();
        let n = NodeId(1);
        c.register(n, ThermostatState::default());
        c.record_local_temperature(n, 2230)?;
        let st = c.read_state(n)?;
        assert_eq!(st.local_temperature_centi_c, 2230);
        Ok(())
    }

    // --- Pinning tests: setpoint arithmetic at the edges, error texts -------

    fn setpoints(heating: i16, cooling: i16) -> ThermostatState {
        ThermostatState {
            heating_setpoint_centi_c: heating,
            cooling_setpoint_centi_c: cooling,
            local_temperature_centi_c: 0,
        }
    }

    #[test]
    fn pin_setpoint_arithmetic_at_the_edges() -> TestResult {
        let c = ThermostatClient::new();
        let n = NodeId(1);
        // The delta is in tenths of a degree: one step is ten 0.01 °C ticks.
        c.register(n, setpoints(2100, 2400));
        assert_eq!(
            c.setpoint_raise_lower(n, SetpointMode::Cool, i8::MIN)?,
            setpoints(2100, 1120)
        );
        assert_eq!(
            c.setpoint_raise_lower(n, SetpointMode::Heat, i8::MAX)?,
            setpoints(3370, 1120)
        );
        assert_eq!(
            c.setpoint_raise_lower(n, SetpointMode::Both, -1)?,
            setpoints(3360, 1110)
        );
        assert_eq!(
            c.setpoint_raise_lower(n, SetpointMode::Both, 0)?,
            setpoints(3360, 1110)
        );
        // Below the household range: clamped to 7 °C.
        assert_eq!(
            c.setpoint_raise_lower(n, SetpointMode::Cool, -100)?,
            setpoints(3360, 700)
        );
        // The addition saturates at the `i16` edges before the clamp.
        c.register(n, setpoints(i16::MAX, i16::MIN));
        assert_eq!(
            c.setpoint_raise_lower(n, SetpointMode::Heat, i8::MAX)?,
            setpoints(3500, i16::MIN)
        );
        assert_eq!(
            c.setpoint_raise_lower(n, SetpointMode::Cool, i8::MIN)?,
            setpoints(3500, 700)
        );
        // A zero delta still clamps setpoints registered outside the range.
        c.register(n, setpoints(0, 9000));
        assert_eq!(
            c.setpoint_raise_lower(n, SetpointMode::Both, 0)?,
            setpoints(700, 3500)
        );
        assert_eq!(c.read_state(n)?, setpoints(700, 3500));
        Ok(())
    }

    #[test]
    fn pin_local_temperature_leaves_the_setpoints_alone() -> TestResult {
        let c = ThermostatClient::new();
        let n = NodeId(1);
        c.register(n, setpoints(2100, 2400));
        c.record_local_temperature(n, i16::MIN)?;
        assert_eq!(
            c.read_state(n)?,
            ThermostatState {
                heating_setpoint_centi_c: 2100,
                cooling_setpoint_centi_c: 2400,
                local_temperature_centi_c: i16::MIN,
            }
        );
        Ok(())
    }

    #[test]
    fn pin_unknown_node_error_texts() -> TestResult {
        let c = ThermostatClient::new();
        let want = "thermostat NodeId(9)";
        let Err(MatterError::NotFound(msg)) =
            c.setpoint_raise_lower(NodeId(9), SetpointMode::Both, 1)
        else {
            return Err("an unknown thermostat was adjusted".into());
        };
        assert_eq!(msg, want);
        let Err(MatterError::NotFound(msg)) = c.read_state(NodeId(9)) else {
            return Err("an unknown thermostat has a state".into());
        };
        assert_eq!(msg, want);
        let Err(MatterError::NotFound(msg)) = c.record_local_temperature(NodeId(9), 0) else {
            return Err("a reading for an unknown thermostat was recorded".into());
        };
        assert_eq!(msg, want);
        Ok(())
    }
}
