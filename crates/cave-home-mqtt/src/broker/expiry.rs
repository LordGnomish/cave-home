// SPDX-License-Identifier: Apache-2.0
//! The Message Expiry Interval of a message (§3.3.2.3.3).
//!
//! It is "the lifetime of the Application Message in seconds", counted from
//! the moment the broker has received the message; that of a Will, from the
//! moment it is published. What waits longer is not sent: neither to a client
//! that is away or slow (`[MQTT-3.3.2-5]`) nor, for a retained message, to a
//! client that subscribes later (§3.3.1.3). What is sent says how much of the
//! time is left (`[MQTT-3.3.2-6]`).

use crate::v5::property::Property;
use std::time::Instant;

/// The Message Expiry Interval, in seconds, if there is one.
pub fn interval(properties: &[Property]) -> Option<u32> {
    properties.iter().find_map(|property| match property {
        Property::MessageExpiryInterval(seconds) => Some(*seconds),
        _ => None,
    })
}

/// Have `properties` say how much time is left at `now` of a message that
/// expires at `expires`: "the received value minus the time that the
/// Application Message has been waiting in the Server". Whole seconds are taken
/// off, so a message that has not waited has the value it was received with.
///
/// Nothing is changed for a message that does not expire.
pub fn set_time_left(properties: &mut [Property], expires: Option<Instant>, now: Option<Instant>) {
    let (Some(expires), Some(now)) = (expires, now) else {
        return;
    };
    let left = expires.saturating_duration_since(now);
    let seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    for property in properties {
        if let Property::MessageExpiryInterval(value) = property {
            *value = u32::try_from(seconds).unwrap_or(u32::MAX);
        }
    }
}
