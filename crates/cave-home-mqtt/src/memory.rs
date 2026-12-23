// SPDX-License-Identifier: Apache-2.0
//! How much memory a message takes while it is kept.
//!
//! What is kept for a client is limited, and the limits are on memory, not on
//! the length of the messages on the wire: a small message takes several times
//! its length. Here is what the buffers count as that a message owns: topic
//! name, payload, properties. Its place in whatever it is kept in comes on top
//! and is counted there.
//!
//! Strings and lists are counted with their capacity. A payload that several
//! clients receive is one buffer in memory and is counted in full for each of
//! them. So the count is what a message takes or more.

use crate::v5::packet::PublishV5;
use crate::v5::property::Property;
use bytes::Bytes;
use std::mem::size_of;

/// What every allocation is counted with on top of its size: 32 bytes.
///
/// An allocator keeps a header for each block and rounds its size up. With
/// the allocator of the GNU C library on a 64-bit target that is at most 23
/// bytes, and no block is smaller than 32.
pub(crate) const PER_ALLOCATION: usize = 32;

/// An allocation of `size` bytes with what the allocator adds to it.
/// Nothing is allocated for no bytes.
pub(crate) const fn allocation(size: usize) -> usize {
    if size == 0 { 0 } else { size + PER_ALLOCATION }
}

/// The buffer of a string, counted with its capacity.
pub(crate) fn text(string: &String) -> usize {
    allocation(string.capacity())
}

/// The buffer of a payload or of other binary data, and the reference
/// count it gets when it is shared: two allocations.
pub(crate) const fn binary(bytes: &Bytes) -> usize {
    if bytes.is_empty() {
        0
    } else {
        allocation(bytes.len()) + PER_ALLOCATION
    }
}

/// The buffers of a message.
pub(crate) fn publish(message: &PublishV5) -> usize {
    text(&message.topic) + properties(&message.properties) + binary(&message.payload)
}

/// A list of properties, counted with its capacity, and what the properties
/// hold.
pub(crate) fn properties(list: &Vec<Property>) -> usize {
    allocation(list.capacity() * size_of::<Property>()) + list.iter().map(property).sum::<usize>()
}

/// The buffers of one property (5.0 §2.2.2.2): the properties that are a
/// UTF-8 string, a string pair or binary data have some, the numbers none.
fn property(property: &Property) -> usize {
    match property {
        Property::ContentType(string)
        | Property::ResponseTopic(string)
        | Property::AssignedClientIdentifier(string)
        | Property::AuthenticationMethod(string)
        | Property::ResponseInformation(string)
        | Property::ServerReference(string)
        | Property::ReasonString(string) => text(string),
        Property::UserProperty(name, value) => text(name) + text(value),
        Property::CorrelationData(bytes) | Property::AuthenticationData(bytes) => binary(bytes),
        Property::PayloadFormatIndicator(_)
        | Property::MessageExpiryInterval(_)
        | Property::SubscriptionIdentifier(_)
        | Property::SessionExpiryInterval(_)
        | Property::ServerKeepAlive(_)
        | Property::RequestProblemInformation(_)
        | Property::WillDelayInterval(_)
        | Property::RequestResponseInformation(_)
        | Property::ReceiveMaximum(_)
        | Property::TopicAliasMaximum(_)
        | Property::TopicAlias(_)
        | Property::MaximumQoS(_)
        | Property::RetainAvailable(_)
        | Property::MaximumPacketSize(_)
        | Property::WildcardSubscriptionAvailable(_)
        | Property::SubscriptionIdentifierAvailable(_)
        | Property::SharedSubscriptionAvailable(_) => 0,
    }
}
