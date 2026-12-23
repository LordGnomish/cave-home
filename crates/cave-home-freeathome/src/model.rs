// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! Data-transfer objects for the SysAP REST JSON responses.
//!
//! The SysAP keys its responses by the System Access Point UUID. The
//! configuration is read by [`cave_home_free_home::SysAp`].

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::error::Result;

/// The `GET devicelist` response: SysAP UUID → serials.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct DeviceListResponse(pub BTreeMap<String, Vec<String>>);

impl DeviceListResponse {
    /// Deserialise from a JSON body.
    pub fn parse(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }

    /// Every device serial across all SysAPs, in deterministic order.
    pub fn serials(&self) -> Vec<&str> {
        self.0
            .values()
            .flat_map(|v| v.iter().map(String::as_str))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICELIST_JSON: &str =
        r#"{ "00000000-0000-0000-0000-000000000000": ["ABB700C12345", "ABB700C99999"] }"#;

    #[test]
    fn parse_devicelist_serials() {
        let dl = DeviceListResponse::parse(DEVICELIST_JSON).expect("parse");
        assert_eq!(dl.serials(), vec!["ABB700C12345", "ABB700C99999"]);
    }
}
