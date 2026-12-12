//! MQTT 5.0 §2.2.2 — Properties.
//!
//! A property block is a Variable Byte Integer length (§2.2.2.1) followed
//! by zero or more properties, each a property Identifier (a Variable
//! Byte Integer, §2.2.2.2) and a value whose wire type is fixed by the
//! identifier. Most identifiers may appear at most once; only User
//! Property (0x26) and Subscription Identifier (0x0B) repeat.
//!
//! Which identifiers a block may hold depends on the packet it is part of
//! (§2.2.2.2, Table 2-4). [`decode_properties_of`] is told the block by a
//! [`PropertyBlock`] and refuses the properties of other packets;
//! [`decode_properties`] reads a block without knowing where it stands.

use super::wire::{
    Error, get_binary, get_string, get_u8, get_u16, get_u32, get_var_int, put_binary, put_string,
    put_u8, put_u16, put_u32, put_var_int,
};
use crate::limits::DEFAULT_MAX_PROPERTIES;
use bytes::{Bytes, BytesMut};

/// A single MQTT 5.0 property (§2.2.2.2). The enum discriminant is *not*
/// the wire identifier; [`Property::identifier`] returns that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Property {
    PayloadFormatIndicator(u8),
    MessageExpiryInterval(u32),
    ContentType(String),
    ResponseTopic(String),
    CorrelationData(Bytes),
    SubscriptionIdentifier(u32),
    SessionExpiryInterval(u32),
    AssignedClientIdentifier(String),
    ServerKeepAlive(u16),
    AuthenticationMethod(String),
    AuthenticationData(Bytes),
    RequestProblemInformation(u8),
    WillDelayInterval(u32),
    RequestResponseInformation(u8),
    ResponseInformation(String),
    ServerReference(String),
    ReasonString(String),
    ReceiveMaximum(u16),
    TopicAliasMaximum(u16),
    TopicAlias(u16),
    MaximumQoS(u8),
    RetainAvailable(u8),
    UserProperty(String, String),
    MaximumPacketSize(u32),
    WildcardSubscriptionAvailable(u8),
    SubscriptionIdentifierAvailable(u8),
    SharedSubscriptionAvailable(u8),
}

impl Property {
    /// The on-wire property identifier byte (§2.2.2.2).
    pub const fn identifier(&self) -> u8 {
        match self {
            Self::PayloadFormatIndicator(_) => 0x01,
            Self::MessageExpiryInterval(_) => 0x02,
            Self::ContentType(_) => 0x03,
            Self::ResponseTopic(_) => 0x08,
            Self::CorrelationData(_) => 0x09,
            Self::SubscriptionIdentifier(_) => 0x0B,
            Self::SessionExpiryInterval(_) => 0x11,
            Self::AssignedClientIdentifier(_) => 0x12,
            Self::ServerKeepAlive(_) => 0x13,
            Self::AuthenticationMethod(_) => 0x15,
            Self::AuthenticationData(_) => 0x16,
            Self::RequestProblemInformation(_) => 0x17,
            Self::WillDelayInterval(_) => 0x18,
            Self::RequestResponseInformation(_) => 0x19,
            Self::ResponseInformation(_) => 0x1A,
            Self::ServerReference(_) => 0x1C,
            Self::ReasonString(_) => 0x1F,
            Self::ReceiveMaximum(_) => 0x21,
            Self::TopicAliasMaximum(_) => 0x22,
            Self::TopicAlias(_) => 0x23,
            Self::MaximumQoS(_) => 0x24,
            Self::RetainAvailable(_) => 0x25,
            Self::UserProperty(..) => 0x26,
            Self::MaximumPacketSize(_) => 0x27,
            Self::WildcardSubscriptionAvailable(_) => 0x28,
            Self::SubscriptionIdentifierAvailable(_) => 0x29,
            Self::SharedSubscriptionAvailable(_) => 0x2A,
        }
    }

    /// §2.2.2 — only User Property and Subscription Identifier may repeat.
    const fn repeatable(id: u8) -> bool {
        id == 0x26 || id == 0x0B
    }

    /// Whether `id` is one of the 27 identifiers of Table 2-4 (§2.2.2.2).
    const fn assigned(id: u8) -> bool {
        matches!(
            id,
            0x01..=0x03 | 0x08 | 0x09 | 0x0B | 0x11..=0x13 | 0x15..=0x1A | 0x1C | 0x1F | 0x21..=0x2A
        )
    }

    fn encode_value(&self, out: &mut BytesMut) -> Result<(), Error> {
        match self {
            Self::PayloadFormatIndicator(v)
            | Self::RequestProblemInformation(v)
            | Self::RequestResponseInformation(v)
            | Self::MaximumQoS(v)
            | Self::RetainAvailable(v)
            | Self::WildcardSubscriptionAvailable(v)
            | Self::SubscriptionIdentifierAvailable(v)
            | Self::SharedSubscriptionAvailable(v) => put_u8(*v, out),
            Self::ServerKeepAlive(v)
            | Self::ReceiveMaximum(v)
            | Self::TopicAliasMaximum(v)
            | Self::TopicAlias(v) => put_u16(*v, out),
            Self::MessageExpiryInterval(v)
            | Self::SessionExpiryInterval(v)
            | Self::WillDelayInterval(v)
            | Self::MaximumPacketSize(v) => put_u32(*v, out),
            Self::SubscriptionIdentifier(v) => put_var_int(*v, out)?,
            Self::ContentType(s)
            | Self::ResponseTopic(s)
            | Self::AssignedClientIdentifier(s)
            | Self::AuthenticationMethod(s)
            | Self::ResponseInformation(s)
            | Self::ServerReference(s)
            | Self::ReasonString(s) => put_string(s, out)?,
            Self::CorrelationData(b) | Self::AuthenticationData(b) => put_binary(b, out)?,
            Self::UserProperty(k, v) => {
                put_string(k, out)?;
                put_string(v, out)?;
            }
        }
        Ok(())
    }

    fn decode_value(id: u8, buf: &mut &[u8]) -> Result<Self, Error> {
        Ok(match id {
            0x01 => Self::PayloadFormatIndicator(get_u8(buf)?),
            0x02 => Self::MessageExpiryInterval(get_u32(buf)?),
            0x03 => Self::ContentType(get_string(buf)?),
            0x08 => Self::ResponseTopic(get_string(buf)?),
            0x09 => Self::CorrelationData(get_binary(buf)?),
            0x0B => {
                let v = get_var_int(buf)?;
                if v == 0 {
                    return Err(Error::ZeroSubscriptionId);
                }
                Self::SubscriptionIdentifier(v)
            }
            0x11 => Self::SessionExpiryInterval(get_u32(buf)?),
            0x12 => Self::AssignedClientIdentifier(get_string(buf)?),
            0x13 => Self::ServerKeepAlive(get_u16(buf)?),
            0x15 => Self::AuthenticationMethod(get_string(buf)?),
            0x16 => Self::AuthenticationData(get_binary(buf)?),
            0x17 => Self::RequestProblemInformation(get_u8(buf)?),
            0x18 => Self::WillDelayInterval(get_u32(buf)?),
            0x19 => Self::RequestResponseInformation(get_u8(buf)?),
            0x1A => Self::ResponseInformation(get_string(buf)?),
            0x1C => Self::ServerReference(get_string(buf)?),
            0x1F => Self::ReasonString(get_string(buf)?),
            0x21 => Self::ReceiveMaximum(get_u16(buf)?),
            0x22 => Self::TopicAliasMaximum(get_u16(buf)?),
            0x23 => Self::TopicAlias(get_u16(buf)?),
            0x24 => Self::MaximumQoS(get_u8(buf)?),
            0x25 => Self::RetainAvailable(get_u8(buf)?),
            0x26 => {
                let k = get_string(buf)?;
                let v = get_string(buf)?;
                Self::UserProperty(k, v)
            }
            0x27 => Self::MaximumPacketSize(get_u32(buf)?),
            0x28 => Self::WildcardSubscriptionAvailable(get_u8(buf)?),
            0x29 => Self::SubscriptionIdentifierAvailable(get_u8(buf)?),
            0x2A => Self::SharedSubscriptionAvailable(get_u8(buf)?),
            other => return Err(Error::UnknownProperty(other)),
        })
    }
}

/// Encode a property block: a Variable Byte Integer length (§2.2.2.1)
/// followed by each property as `identifier || value`.
///
/// # Errors
/// Returns [`Error::Malformed`] for a string or binary value longer than
/// 65 535 bytes, and [`Error::VarIntTooLong`] for a Subscription Identifier
/// or a block length above 268 435 455; `out` is left untouched then.
pub fn encode_properties(props: &[Property], out: &mut BytesMut) -> Result<(), Error> {
    let mut body = BytesMut::new();
    for p in props {
        put_u8(p.identifier(), &mut body);
        p.encode_value(&mut body)?;
    }
    put_var_int(
        u32::try_from(body.len()).map_err(|_| Error::VarIntTooLong)?,
        out,
    )?;
    out.extend_from_slice(&body);
    Ok(())
}

/// The place of a property block: one of the thirteen control packets that
/// end their variable header with one, or the Will Properties in the
/// payload of a CONNECT (§2.2.2).
///
/// The place decides which properties a block may hold. Table 2-4
/// (§2.2.2.2) says so identifier by identifier; here it is written down
/// place by place, from the section that describes the properties of each
/// packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyBlock {
    /// §3.1.2.11 CONNECT Properties.
    Connect,
    /// §3.1.3.2 Will Properties.
    Will,
    /// §3.2.2.3 CONNACK Properties.
    ConnAck,
    /// §3.3.2.3 PUBLISH Properties.
    Publish,
    /// §3.4.2.2 PUBACK Properties.
    PubAck,
    /// §3.5.2.2 PUBREC Properties.
    PubRec,
    /// §3.6.2.2 PUBREL Properties.
    PubRel,
    /// §3.7.2.2 PUBCOMP Properties.
    PubComp,
    /// §3.8.2.1 SUBSCRIBE Properties.
    Subscribe,
    /// §3.9.2.1 SUBACK Properties.
    SubAck,
    /// §3.10.2.1 UNSUBSCRIBE Properties.
    Unsubscribe,
    /// §3.11.2.1 UNSUBACK Properties.
    UnsubAck,
    /// §3.14.2.2 DISCONNECT Properties.
    Disconnect,
    /// §3.15.2.2 AUTH Properties.
    Auth,
}

impl PropertyBlock {
    /// The name the standard gives the packet; "Will Properties" for the
    /// Will Properties of a CONNECT.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Connect => "CONNECT",
            Self::Will => "Will Properties",
            Self::ConnAck => "CONNACK",
            Self::Publish => "PUBLISH",
            Self::PubAck => "PUBACK",
            Self::PubRec => "PUBREC",
            Self::PubRel => "PUBREL",
            Self::PubComp => "PUBCOMP",
            Self::Subscribe => "SUBSCRIBE",
            Self::SubAck => "SUBACK",
            Self::Unsubscribe => "UNSUBSCRIBE",
            Self::UnsubAck => "UNSUBACK",
            Self::Disconnect => "DISCONNECT",
            Self::Auth => "AUTH",
        }
    }

    /// Whether the property with this identifier belongs in the block: the
    /// identifiers are those of the properties its section describes, in
    /// the order of that section.
    #[must_use]
    pub const fn admits(self, identifier: u8) -> bool {
        match self {
            // §3.1.2.11.2-10: Session Expiry Interval, Receive Maximum,
            // Maximum Packet Size, Topic Alias Maximum, Request Response
            // Information, Request Problem Information, User Property,
            // Authentication Method, Authentication Data.
            Self::Connect => matches!(
                identifier,
                0x11 | 0x21 | 0x27 | 0x22 | 0x19 | 0x17 | 0x26 | 0x15 | 0x16
            ),
            // §3.1.3.2.2-8: Will Delay Interval, Payload Format Indicator,
            // Message Expiry Interval, Content Type, Response Topic,
            // Correlation Data, User Property.
            Self::Will => matches!(identifier, 0x18 | 0x01 | 0x02 | 0x03 | 0x08 | 0x09 | 0x26),
            // §3.2.2.3.2-18: Session Expiry Interval, Receive Maximum,
            // Maximum QoS, Retain Available, Maximum Packet Size, Assigned
            // Client Identifier, Topic Alias Maximum, Reason String, User
            // Property, Wildcard Subscription Available, Subscription
            // Identifiers Available, Shared Subscription Available, Server
            // Keep Alive, Response Information, Server Reference,
            // Authentication Method, Authentication Data.
            Self::ConnAck => matches!(
                identifier,
                0x11 | 0x21
                    | 0x24
                    | 0x25
                    | 0x27
                    | 0x12
                    | 0x22
                    | 0x1F
                    | 0x26
                    | 0x28
                    | 0x29
                    | 0x2A
                    | 0x13
                    | 0x1A
                    | 0x1C
                    | 0x15
                    | 0x16
            ),
            // §3.3.2.3.2-9: Payload Format Indicator, Message Expiry
            // Interval, Topic Alias, Response Topic, Correlation Data, User
            // Property, Subscription Identifier, Content Type.
            Self::Publish => matches!(
                identifier,
                0x01 | 0x02 | 0x23 | 0x08 | 0x09 | 0x26 | 0x0B | 0x03
            ),
            // §3.4.2.2, §3.5.2.2, §3.6.2.2, §3.7.2.2, §3.9.2.1, §3.11.2.1:
            // Reason String, User Property.
            Self::PubAck
            | Self::PubRec
            | Self::PubRel
            | Self::PubComp
            | Self::SubAck
            | Self::UnsubAck => matches!(identifier, 0x1F | 0x26),
            // §3.8.2.1.2-3: Subscription Identifier, User Property.
            Self::Subscribe => matches!(identifier, 0x0B | 0x26),
            // §3.10.2.1.2: User Property.
            Self::Unsubscribe => identifier == 0x26,
            // §3.14.2.2.2-5: Session Expiry Interval, Reason String, User
            // Property, Server Reference.
            Self::Disconnect => matches!(identifier, 0x11 | 0x1F | 0x26 | 0x1C),
            // §3.15.2.2.2-5: Authentication Method, Authentication Data,
            // Reason String, User Property.
            Self::Auth => matches!(identifier, 0x15 | 0x16 | 0x1F | 0x26),
        }
    }

    /// Whether the property with this identifier may appear more than once
    /// in the block. User Property may, in every block ("The User Property
    /// is allowed to appear multiple times", §3.1.2.11.8 and the section of
    /// every other block). Subscription Identifier may in a PUBLISH, which
    /// carries one for each subscription it matched (§3.3.2.3.8); a
    /// SUBSCRIBE has at most one (§3.8.2.1.2). For every other property its
    /// section says "It is a Protocol Error to include … more than once".
    #[must_use]
    pub const fn repeats(self, identifier: u8) -> bool {
        identifier == 0x26 || (identifier == 0x0B && matches!(self, Self::Publish))
    }

    /// What a block that holds the property of another packet is refused
    /// with.
    const fn misplaced(self) -> Error {
        Error::Malformed(match self {
            Self::Connect => "CONNECT with a property of another packet (§2.2.2.2)",
            Self::Will => "Will Properties with a property of another packet (§2.2.2.2)",
            Self::ConnAck => "CONNACK with a property of another packet (§2.2.2.2)",
            Self::Publish => "PUBLISH with a property of another packet (§2.2.2.2)",
            Self::PubAck => "PUBACK with a property of another packet (§2.2.2.2)",
            Self::PubRec => "PUBREC with a property of another packet (§2.2.2.2)",
            Self::PubRel => "PUBREL with a property of another packet (§2.2.2.2)",
            Self::PubComp => "PUBCOMP with a property of another packet (§2.2.2.2)",
            Self::Subscribe => "SUBSCRIBE with a property of another packet (§2.2.2.2)",
            Self::SubAck => "SUBACK with a property of another packet (§2.2.2.2)",
            Self::Unsubscribe => "UNSUBSCRIBE with a property of another packet (§2.2.2.2)",
            Self::UnsubAck => "UNSUBACK with a property of another packet (§2.2.2.2)",
            Self::Disconnect => "DISCONNECT with a property of another packet (§2.2.2.2)",
            Self::Auth => "AUTH with a property of another packet (§2.2.2.2)",
        })
    }
}

/// Decode a property block from the cursor, advancing past it.
///
/// The block is read without regard to the packet it is part of: every
/// assigned identifier is taken, and User Property and Subscription
/// Identifier may repeat. [`decode_properties_of`] is the decoder for a
/// block whose place is known.
///
/// # Errors
/// Returns [`Error::Underflow`] for a truncated block or value,
/// [`Error::UnknownProperty`] or [`Error::DuplicateProperty`] for an
/// identifier that is not assigned or must not repeat, and
/// [`Error::ZeroSubscriptionId`], [`Error::BadUtf8`] or
/// [`Error::VarIntTooLong`] for a malformed value; the block is not
/// consumed then. Returns [`Error::TooManyProperties`] for a block of more
/// than [`DEFAULT_MAX_PROPERTIES`] properties.
pub fn decode_properties(buf: &mut &[u8]) -> Result<Vec<Property>, Error> {
    decode_block(None, buf, DEFAULT_MAX_PROPERTIES)
}

/// Decode the property block of `block` from the cursor, advancing past it.
///
/// §2.2.2.2: "A Control Packet which contains an Identifier which is not
/// valid for its packet type […] is a Malformed Packet." The block is
/// refused at the first identifier that [`PropertyBlock::admits`] does not
/// list for it; neither the value of that property nor the rest of the
/// block is decoded. A property that is in its place may appear more than
/// once only where [`PropertyBlock::repeats`] says so.
///
/// # Errors
/// Returns [`Error::Malformed`] for the property of another packet, and
/// otherwise what [`decode_properties`] returns: [`Error::Underflow`] for a
/// truncated block or value, [`Error::UnknownProperty`] or
/// [`Error::DuplicateProperty`] for an identifier that is not assigned or
/// must not repeat, and [`Error::ZeroSubscriptionId`], [`Error::BadUtf8`]
/// or [`Error::VarIntTooLong`] for a malformed value; the block is not
/// consumed then. Returns [`Error::TooManyProperties`] for a block of more
/// than [`DEFAULT_MAX_PROPERTIES`] properties.
pub fn decode_properties_of(block: PropertyBlock, buf: &mut &[u8]) -> Result<Vec<Property>, Error> {
    decode_block(Some(block), buf, DEFAULT_MAX_PROPERTIES)
}

/// Decode the property block of `block` from the cursor, advancing past it,
/// if it holds no more than `max_properties` properties.
///
/// The properties of a block are counted as they stand in it, whatever
/// their identifiers. The decoder stops at the limit: when a property
/// follows the last one the limit allows, the block is refused, and neither
/// that property nor anything behind it is decoded.
///
/// # Errors
/// Returns [`Error::TooManyProperties`] for a block above the limit, and
/// otherwise what [`decode_properties_of`] returns.
pub fn decode_properties_within(
    block: PropertyBlock,
    buf: &mut &[u8],
    max_properties: usize,
) -> Result<Vec<Property>, Error> {
    decode_block(Some(block), buf, max_properties)
}

/// Decode a property block of at most `max` properties, for the place
/// `place` if one is given.
fn decode_block(
    place: Option<PropertyBlock>,
    buf: &mut &[u8],
    max: usize,
) -> Result<Vec<Property>, Error> {
    let len = get_var_int(buf)? as usize;
    if buf.len() < len {
        return Err(Error::Underflow {
            needed: len - buf.len(),
        });
    }
    let (mut block, rest) = buf.split_at(len);
    let mut props = Vec::new();
    let mut seen = [false; 0x2B];
    while !block.is_empty() {
        if props.len() >= max {
            return Err(Error::TooManyProperties { max });
        }
        let id = get_var_int(&mut block)?;
        let id = u8::try_from(id).map_err(|_| Error::UnknownProperty(0xff))?;
        let repeatable = match place {
            Some(place) => {
                // An identifier that is not assigned at all is reported as
                // that, by `decode_value` below.
                if Property::assigned(id) && !place.admits(id) {
                    return Err(place.misplaced());
                }
                place.repeats(id)
            }
            None => Property::repeatable(id),
        };
        if !repeatable {
            if (id as usize) < seen.len() && seen[id as usize] {
                return Err(Error::DuplicateProperty(id));
            }
            if (id as usize) < seen.len() {
                seen[id as usize] = true;
            }
        }
        props.push(Property::decode_value(id, &mut block)?);
    }
    *buf = rest;
    Ok(props)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::{Bytes, BytesMut};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn round_trip(props: &[Property]) -> Result<Vec<Property>, Error> {
        let mut buf = BytesMut::new();
        encode_properties(props, &mut buf)?;
        let mut cursor: &[u8] = &buf;
        let decoded = decode_properties(&mut cursor)?;
        assert!(cursor.is_empty(), "decoder must consume the whole block");
        Ok(decoded)
    }

    #[test]
    fn empty_property_set_is_a_single_zero_length_byte() -> TestResult {
        // §2.2.1.1: the Property Length is a Variable Byte Integer; an
        // empty set is encoded as the single byte 0x00.
        let mut buf = BytesMut::new();
        encode_properties(&[], &mut buf)?;
        assert_eq!(&buf[..], &[0x00]);
        assert_eq!(round_trip(&[])?, Vec::<Property>::new());
        Ok(())
    }

    #[test]
    fn mixed_property_set_round_trips_in_order() -> TestResult {
        // One of every wire data-type: byte, u32, utf8, binary, var-int,
        // and a repeated UTF-8 string pair (§2.2.2.2 User Property).
        let props = vec![
            Property::PayloadFormatIndicator(1),
            Property::MessageExpiryInterval(3600),
            Property::ContentType("application/json".into()),
            Property::ResponseTopic("home/reply".into()),
            Property::CorrelationData(Bytes::from_static(b"\x00\x01\xff")),
            Property::SubscriptionIdentifier(268_435_455),
            Property::UserProperty("region".into(), "loft".into()),
            Property::UserProperty("region".into(), "loft".into()),
        ];
        assert_eq!(round_trip(&props)?, props);
        Ok(())
    }

    #[test]
    fn connect_scoped_properties_round_trip() -> TestResult {
        let props = vec![
            Property::SessionExpiryInterval(120),
            Property::ReceiveMaximum(20),
            Property::MaximumPacketSize(1 << 20),
            Property::TopicAliasMaximum(10),
            Property::RequestResponseInformation(1),
            Property::RequestProblemInformation(0),
            Property::AuthenticationMethod("SCRAM-SHA-256".into()),
            Property::AuthenticationData(Bytes::from_static(b"nonce")),
        ];
        assert_eq!(round_trip(&props)?, props);
        Ok(())
    }

    #[test]
    fn length_prefix_is_a_variable_byte_integer() -> TestResult {
        // A reason string >127 bytes forces a 2-byte property-length prefix.
        let long = "x".repeat(300);
        let props = vec![Property::ReasonString(long)];
        let mut buf = BytesMut::new();
        encode_properties(&props, &mut buf)?;
        // 0xAF 0x02 == 303 (1 id byte + 2 string-length bytes + 300 text).
        // Just assert it round-trips and the first length byte has the
        // continuation bit set (value > 127).
        assert!(buf[0] & 0x80 != 0, "multi-byte var-int length expected");
        assert_eq!(round_trip(&props)?, props);
        Ok(())
    }

    #[test]
    fn decode_rejects_unknown_property_identifier() {
        // 0x07 is not an assigned property identifier in §2.2.2.2.
        let mut buf = BytesMut::new();
        buf.extend_from_slice(&[0x02, 0x07, 0x00]); // len=2, id=0x07, ...
        let mut cursor: &[u8] = &buf;
        assert!(matches!(
            decode_properties(&mut cursor),
            Err(crate::v5::Error::UnknownProperty(0x07))
        ));
    }

    #[test]
    fn decode_rejects_truncated_property_block() {
        // Declares 10 bytes of properties but supplies none.
        let mut buf = BytesMut::new();
        buf.extend_from_slice(&[0x0a]);
        let mut cursor: &[u8] = &buf;
        assert!(matches!(
            decode_properties(&mut cursor),
            Err(crate::v5::Error::Underflow { .. })
        ));
    }
}
