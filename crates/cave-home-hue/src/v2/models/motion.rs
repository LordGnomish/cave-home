// SPDX-License-Identifier: Apache-2.0
// Portions of aiohue (Apache-2.0): copyright 2018 Paulus Schoutsen
// Copyright 2026 cave-home contributors
// Source: home-assistant-libs/aiohue aiohue/v2/models/motion.py
//! v2 Motion sensor. Mirrors `aiohue.v2.models.motion`.
//!
//! Reference: <https://developers.meethue.com/develop/hue-api-v2/api-reference/#resource_motion>

use crate::v2::models::feature::MotionReport;
use crate::v2::models::resource::{ResourceIdentifier, ResourceTypes};
use serde::{Deserialize, Serialize};

/// `aiohue.v2.models.motion.MotionSensingFeature`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MotionSensingFeature {
    pub motion_valid: bool,
    pub motion_report: Option<MotionReport>,
}

/// `aiohue.v2.models.motion.Motion`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Motion {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_v1: Option<String>,
    pub owner: ResourceIdentifier,
    pub enabled: bool,
    /// Some bridges leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<MotionSensingFeature>,
    #[serde(default = "default_motion_type", rename = "type")]
    pub type_: ResourceTypes,
}

const fn default_motion_type() -> ResourceTypes {
    ResourceTypes::Motion
}

impl Motion {
    /// Convenience: is the sensor reporting motion right now? `None` if no
    /// report is available (sensor hasn't fired since boot), and if the bridge
    /// says that the last one does not count any more
    /// (`MotionSensingFeature.value`).
    #[must_use]
    pub fn is_motion(&self) -> Option<bool> {
        let motion = self.motion.as_ref().filter(|motion| motion.motion_valid)?;
        motion.motion_report.as_ref().map(|r| r.motion)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn motion_decodes_active_state() -> TestResult {
        let m: Motion = serde_json::from_value(json!({
            "id": "motion-1",
            "owner": {"rid": "device-1", "rtype": "device"},
            "enabled": true,
            "motion": {
                "motion_valid": true,
                "motion_report": {"changed": "2026-05-17T20:00:00.000Z", "motion": true}
            },
            "type": "motion"
        }))?;
        assert!(m.enabled);
        assert_eq!(m.is_motion(), Some(true));
        Ok(())
    }

    #[test]
    fn a_report_that_does_not_count_or_is_left_out_says_nothing() -> TestResult {
        let mut motion = json!({
            "id": "motion-1", "owner": {"rid": "device-1", "rtype": "device"},
            "enabled": true, "type": "motion", "motion": {
                "motion_valid": false,
                "motion_report": {"changed": "2026-05-17T20:00:00.000Z", "motion": true},
            },
        });
        let m: Motion = serde_json::from_value(motion.clone())?;
        assert_eq!(m.is_motion(), None);
        motion["motion"].take();
        let m: Motion = serde_json::from_value(motion.clone())?;
        assert_eq!(m.is_motion(), None);
        Ok(())
    }

    #[test]
    fn motion_handles_no_report() -> TestResult {
        let m: Motion = serde_json::from_value(json!({
            "id": "motion-1",
            "owner": {"rid": "device-1", "rtype": "device"},
            "enabled": false,
            "motion": {"motion_valid": false, "motion_report": null},
            "type": "motion"
        }))?;
        assert!(!m.enabled);
        assert_eq!(m.is_motion(), None);
        Ok(())
    }
}
