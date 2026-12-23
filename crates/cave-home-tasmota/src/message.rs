// SPDX-License-Identifier: Apache-2.0
//! Messages of devices, and for them.

use crate::topic::DeviceTopic;
use serde_json::Value;

/// The largest payload that is read: four times the largest message the
/// documentation names, a part of a file with up to 4 kB (MQTT, "Transfer
/// files over MQTT"). What devices say about themselves is much shorter.
const LARGEST_PAYLOAD: usize = 16 * 1024;

/// A message for a device.
///
/// It is to be published **without the retain flag**. A command that the
/// broker keeps is carried out again whenever the device connects; the
/// documentation calls lamps that switch by themselves for that reason a
/// common mistake (MQTT, "Retained MQTT Messages").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    /// Where to publish it.
    pub topic: String,
    /// What to publish. Empty for a question about the current value.
    pub payload: String,
}

/// A message of a device, made by [`FullTopic::incoming`].
///
/// [`FullTopic::incoming`]: crate::FullTopic::incoming
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming<'m> {
    pub(crate) device: DeviceTopic,
    /// On `tele`, not on `stat`.
    pub(crate) by_itself: bool,
    /// The last part of the topic, the name of the message.
    pub(crate) about: &'m str,
    pub(crate) payload: &'m [u8],
    pub(crate) retained: bool,
}

impl Incoming<'_> {
    /// The device it is from.
    #[must_use]
    pub const fn device(&self) -> &DeviceTopic {
        &self.device
    }

    /// Whether a hub that does not know the device should begin to get to
    /// know it: this is a message that only a device sends, its `LWT`, or its
    /// regular report for a device that is set not to have anything retained
    /// (`SetOption104`).
    ///
    /// Other topics are no proof. A household can have its devices publish
    /// anything anywhere, and the documentation shows how.
    #[must_use]
    pub fn introduces_a_device(&self) -> bool {
        if self.is_last_will() {
            return matches!(self.payload, b"Online" | b"Offline");
        }
        self.by_itself
            && self.about == "STATE"
            && self
                .text()
                .is_some_and(|text| matches!(serde_json::from_str(text), Ok(Value::Object(_))))
    }

    /// Whether the broker may have published it for the device.
    pub(crate) fn is_last_will(&self) -> bool {
        self.by_itself && self.about == "LWT"
    }

    /// The payload, if it is a text of a size that a device sends.
    pub(crate) fn text(&self) -> Option<&str> {
        if self.payload.len() > LARGEST_PAYLOAD {
            return None;
        }
        std::str::from_utf8(self.payload).ok()
    }
}
