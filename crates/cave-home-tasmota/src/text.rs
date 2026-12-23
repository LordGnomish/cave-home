// SPDX-License-Identifier: Apache-2.0
//! Texts that a household can choose.

/// How many characters all text settings of a device have together
/// (documentation, Commands, "Commands List"). No single one is longer.
const LONGEST: usize = 698;

/// Whether `text` can be a setting of a device.
pub fn is_short_enough(text: &str) -> bool {
    text.chars().count() <= LONGEST
}
