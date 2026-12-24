// SPDX-License-Identifier: Apache-2.0
//! The answers of Home Assistant (`tools/compare.py`), for the tests.

use serde_json::Value;
use std::error::Error;

const MANIFEST: &str = include_str!("../parity.manifest.toml");

/// The answers in `text`, and that they are from the release that is followed,
/// which stands in the manifest and nowhere else.
pub fn answers(text: &str) -> Result<Value, Box<dyn Error>> {
    let mut answers: Value = serde_json::from_str(text)?;
    let mut lines = MANIFEST.lines();
    let release = lines.find_map(|line| line.strip_prefix("upstream_release = "));
    let release = release.ok_or("no release")?.trim_matches('"');
    let from = format!("Home Assistant {release} (Apache-2.0)");
    if answers["from"] != from {
        return Err(format!("the answers are from {} and not {from}", answers["from"]).into());
    }
    Ok(answers["cases"].take())
}

#[test]
fn the_homes_are_from_the_release_that_is_followed() -> Result<(), Box<dyn Error>> {
    answers(include_str!("../tests/compared/homes.json")).map(drop)
}
