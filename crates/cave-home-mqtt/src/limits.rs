//! How much of what repeats the decoders take in one control packet.
//!
//! Two things can repeat in a control packet as often as its size allows:
//! the properties of a property block that are allowed to repeat (MQTT 5.0
//! §2.2.2: User Property in every block, Subscription Identifier in a
//! PUBLISH), and the topic filters of a SUBSCRIBE or an UNSUBSCRIBE (5.0
//! §3.8.3 and §3.10.3, 3.1.1 §3.8.3 and §3.10.3). Decoding makes a list
//! entry of each, and an entry takes more room than its bytes did in the
//! frame. [`DecodeLimits`] bounds both lists, and the decoders stop at a
//! limit: nothing behind the last entry they take is decoded.
//!
//! The standards have no such limits. A packet above one is not malformed;
//! it exceeds a limit of this implementation, for which 5.0 has the Reason
//! Code 0x97, Quota exceeded: "An implementation or administrative imposed
//! limit has been exceeded" (5.0 §3.2.2.2, §3.14.2.1). 3.1.1 has no code for
//! it; a server closes the connection (3.1.1 §4.8).

/// The most properties in one property block unless set otherwise: 256.
///
/// The standard defines at most 17 different properties for one block (the
/// CONNACK, 5.0 §3.2.2.3); what goes beyond that are User Properties, and
/// in a PUBLISH one Subscription Identifier for each subscription it
/// matched.
pub const DEFAULT_MAX_PROPERTIES: usize = 256;

/// The most topic filters in one SUBSCRIBE or UNSUBSCRIBE unless set
/// otherwise: 1024.
///
/// Clients that subscribe in bulk send several hundred topic filters in one
/// packet; the limit is well above that.
pub const DEFAULT_MAX_TOPIC_FILTERS: usize = 1024;

/// What the decoders take in one control packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeLimits {
    /// The most properties in one property block. The property block of a
    /// CONNECT and its Will Properties are two blocks.
    pub max_properties: usize,
    /// The most topic filters in one SUBSCRIBE or UNSUBSCRIBE.
    pub max_topic_filters: usize,
}

impl DecodeLimits {
    /// [`DEFAULT_MAX_PROPERTIES`] and [`DEFAULT_MAX_TOPIC_FILTERS`]: the
    /// limits of the decode functions that are not given any.
    pub const DEFAULT: Self = Self {
        max_properties: DEFAULT_MAX_PROPERTIES,
        max_topic_filters: DEFAULT_MAX_TOPIC_FILTERS,
    };
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
