// SPDX-License-Identifier: Apache-2.0
//! Texts that a household can choose.

use serde_json::Value;

/// How many characters all text settings of a device have together
/// (documentation, Commands, "Commands List"). No single one is longer.
const LONGEST: usize = 698;

/// The name a device has before the household gives it one (documentation,
/// MQTT, "Configure MQTT using `WebUI`").
const GENERIC_NAME: &str = "Tasmota";

/// Whether `text` can be a setting of a device.
pub fn is_short_enough(text: &str) -> bool {
    text.chars().count() <= LONGEST
}

/// The text in `value`, without spaces around it.
pub fn setting(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    is_short_enough(text).then(|| text.trim().to_owned())
}

/// `name`, unless it is empty or the one that every device comes with.
pub fn given_name(name: &str) -> Option<&str> {
    (!name.is_empty() && name != GENERIC_NAME).then_some(name)
}
