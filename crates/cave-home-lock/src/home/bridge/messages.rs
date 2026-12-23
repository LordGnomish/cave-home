// SPDX-License-Identifier: Apache-2.0
//! What a bridge says (Bridge HTTP API 1.13.3, section 5).

use crate::home::bell::Ring;
use crate::home::codes::{self, Kind, NukiId};
use crate::home::words::one_line;
use serde_json::Value;
use std::collections::BTreeSet;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// What a lock has said to the bridge last.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Words {
    pub state: Option<u8>,
    pub mode: Option<u8>,
    pub door: Option<u8>,
    pub battery_percent: Option<u8>,
    pub battery_critical: Option<bool>,
    pub battery_charging: Option<bool>,
    pub keypad_battery_critical: Option<bool>,
    pub ring: Option<Ring>,
}

impl Words {
    fn read(said: &Value) -> Self {
        let number = |name: &str| said[name].as_u64().and_then(|code| u8::try_from(code).ok());
        let is_so = |name: &str| said[name].as_bool();
        let rung = said["ringactionTimestamp"].as_str();
        let rung = rung.and_then(|time| OffsetDateTime::parse(time, &Rfc3339).ok());
        Self {
            state: number("state"),
            mode: number("mode"),
            door: number("doorsensorState"),
            battery_percent: number("batteryChargeState").filter(|percent| *percent <= 100),
            battery_critical: is_so("batteryCritical"),
            battery_charging: is_so("batteryCharging"),
            keypad_battery_critical: is_so("keypadBatteryCritical"),
            ring: rung.map(|at| Ring {
                at,
                is_now: is_so("ringactionState"),
            }),
        }
    }
}

/// A lock or an Opener that the bridge knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: NukiId,
    pub device_type: u8,
    pub kind: Kind,
    pub model: &'static str,
    pub name: String,
    pub words: Words,
    /// When the bridge has heard them.
    pub heard: Option<String>,
}

/// JSON, also if there are signs in it that do not belong there. A bridge with
/// the firmware 2.18.0 writes some into the addresses it calls:
/// <https://developer.nuki.io/t/41440>.
fn json(body: &[u8]) -> Option<Value> {
    let clean: Vec<u8> = body
        .iter()
        .map(|byte| if *byte < b' ' { b' ' } else { *byte })
        .collect();
    serde_json::from_slice(&clean).ok()
}

/// The answer to `/list`, without what is no lock and no Opener. `None` if it is
/// no list.
pub fn list(body: &[u8]) -> Option<Vec<Listed>> {
    let Value::Array(devices) = json(body)? else {
        return None;
    };
    Some(devices.iter().filter_map(listed).collect())
}

fn listed(device: &Value) -> Option<Listed> {
    let id = NukiId(u32::try_from(device["nukiId"].as_u64()?).ok()?);
    // The first bridges knew only the first lock, and did not say so.
    let device_type = match &device["deviceType"] {
        Value::Null => 0,
        other => u8::try_from(other.as_u64()?).ok()?,
    };
    let (kind, model) = codes::kind(device_type)?;
    let name = device["name"].as_str().and_then(one_line);
    let state = &device["lastKnownState"];
    Some(Listed {
        id,
        device_type,
        kind,
        model,
        name: name.unwrap_or_else(|| format!("Nuki {id}")),
        words: Words::read(state),
        heard: state["timestamp"].as_str().map(str::to_owned),
    })
}

/// The answer to `/lockState`. `None` if the lock has not said anything.
pub fn lock_state(body: &[u8]) -> Option<Words> {
    let said = json(body)?;
    is_done(&said).then(|| Words::read(&said))
}

/// Whether `body` says that something was done. `None` if it does not say.
pub fn success(body: &[u8]) -> Option<bool> {
    json(body)?["success"].as_bool()
}

fn is_done(said: &Value) -> bool {
    said["success"] == true
}

/// The locks that the bridge can hear at the moment, out of the answer to
/// `/info`. `None` if it does not say.
pub fn in_range(body: &[u8]) -> Option<BTreeSet<NukiId>> {
    let said = json(body)?;
    let found = said["scanResults"].as_array()?;
    let ids = found
        .iter()
        .filter_map(|device| u32::try_from(device["nukiId"].as_u64()?).ok());
    Some(ids.map(NukiId).collect())
}

/// The addresses that the bridge calls, by their number, out of the answer to
/// `/callback/list`.
pub fn callbacks(body: &[u8]) -> Option<Vec<(u64, String)>> {
    let said = json(body)?;
    let callbacks = said["callbacks"].as_array()?.iter();
    let callbacks = callbacks.filter_map(|callback| {
        let url = callback["url"].as_str()?;
        Some((callback["id"].as_u64()?, url.to_owned()))
    });
    Some(callbacks.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_has_the_locks_and_openers_that_are_known() -> Result<(), &'static str> {
        let body = br#"[
            {"nukiId": 721482180, "deviceType": 4, "name": "Front door", "lastKnownState":
                {"mode": 2, "state": 3, "batteryCritical": false, "batteryChargeState": 61,
                 "doorsensorState": 2, "timestamp": "2026-12-23T18:00:00+00:00"}},
            {"nukiId": 7, "name": "Cellar"},
            {"nukiId": 8, "deviceType": 9, "name": "Something new"},
            {"nukiId": 5000000000, "deviceType": 0},
            {"deviceType": 0}, 3]"#;
        let list = list(body).ok_or("no list")?;
        let names: Vec<_> = list.iter().map(|lock| lock.name.as_str()).collect();
        assert_eq!(names, ["Front door", "Cellar"]);
        let [front, cellar] = &list[..] else {
            return Err("two locks");
        };
        assert_eq!(front.id.to_string(), "2B00F1C4");
        assert_eq!(front.words.state, Some(3));
        assert_eq!(front.words.battery_percent, Some(61));
        assert_eq!(front.words.battery_charging, None);
        assert_eq!(cellar.device_type, 0);
        assert_eq!(cellar.words, Words::default());
        assert_eq!(cellar.heard, None);
        Ok(())
    }

    #[test]
    fn what_is_no_answer_is_none() {
        for body in [&b""[..], b"{}", b"<html>", b"[1"] {
            assert_eq!(list(body), None);
            assert_eq!(lock_state(body), None);
            assert_eq!(success(body), None);
            assert_eq!(in_range(body), None);
            assert_eq!(callbacks(body), None);
        }
        // The lock was asked, and has not answered.
        assert_eq!(lock_state(br#"{"state": 1, "success": false}"#), None);
        assert_eq!(success(br#"{"success": false}"#), Some(false));
    }

    #[test]
    fn a_list_of_addresses_with_strange_signs_is_read() {
        let body = b"{\"callbacks\": [{\"id\": 2, \"url\": \"http\x053A%2F%2Fexample\"}]}";
        let expected = vec![(2, "http 3A%2F%2Fexample".to_owned())];
        assert_eq!(callbacks(body), Some(expected));
    }
}
