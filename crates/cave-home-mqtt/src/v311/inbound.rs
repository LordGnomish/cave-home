//! What a 3.1.1 client sends: the checks the server owes each packet, and
//! the packet in the broker's MQTT 5.0 terms.

use crate::broker::topic::{valid_topic_filter, valid_topic_name};
use crate::codec::{CodecError, decode_packet_within, decode_var_int};
use crate::limits::DecodeLimits;
use crate::packet::{Packet, PacketType, Publish, QoS, Subscribe, Unsubscribe};
use crate::v5::packet::{
    ConnectV5, DisconnectV5, PacketV5, PubAckV5, PubCompV5, PubRecV5, PubRelV5, PublishV5,
    RetainHandling, SubscribeV5, SubscriptionV5, UnsubscribeV5, Will,
};
use crate::v5::property::Property;
use crate::v5::reason::ReasonCode;
use bytes::Bytes;
use thiserror::Error;

/// Why the server closes the Network Connection of a 3.1.1 client
/// (`[MQTT-4.8.0-1]`).
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Violation {
    /// The 3.1.1 codec refused the frame.
    #[error(transparent)]
    Codec(#[from] CodecError),
    #[error("{packet:?} with reserved fixed-header flags 0x{flags:x} [MQTT-2.2.2-2]")]
    ReservedFlags { packet: PacketType, flags: u8 },
    #[error("{0:?} is a packet only servers send (§2.2.1)")]
    ServerPacket(PacketType),
    #[error("the first packet is {0:?}, not CONNECT [MQTT-3.1.0-1]")]
    NotConnect(PacketType),
    #[error("a second CONNECT [MQTT-3.1.0-2]")]
    SecondConnect,
    #[error("{packet:?} with a Remaining Length of {remaining} instead of 2")]
    Length {
        packet: PacketType,
        remaining: usize,
    },
    #[error("{0} byte(s) after the last field of the packet")]
    TrailingBytes(usize),
    #[error("CONNECT with the reserved flag set [MQTT-3.1.2-3]")]
    ReservedConnectFlag,
    #[error(
        "CONNECT flags 0x{0:02x}: Will QoS 3, or Will QoS / Will Retain without the Will Flag [MQTT-3.1.2-11] [MQTT-3.1.2-14]"
    )]
    WillFlags(u8),
    #[error("CONNECT with a password but no user name [MQTT-3.1.2-22]")]
    PasswordWithoutUserName,
    #[error("a string with the null character U+0000 [MQTT-1.5.3-2]")]
    NullCharacter,
    #[error("{0:?} is not a Topic Name [MQTT-4.7.1-1] [MQTT-4.7.3-1]")]
    TopicName(String),
    #[error("{0:?} is not a Topic Filter [MQTT-4.7.1-2] [MQTT-4.7.1-3] [MQTT-4.7.3-1]")]
    TopicFilter(String),
    #[error("{0:?} with packet identifier 0 [MQTT-2.3.1-1]")]
    ZeroPacketId(PacketType),
    #[error("PUBLISH at QoS 0 with the DUP flag [MQTT-3.3.1-2]")]
    DupAtQos0,
}

/// What the first frame of a connection asks for (§3.1.2.1 protocol name,
/// §3.1.2.2 protocol level).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// A CONNECT for protocol name "MQTT" at level 4: MQTT 3.1.1.
    V311,
    /// A CONNECT for protocol name "MQTT" at a level that is neither 4 nor
    /// 5: answered with CONNACK return code 0x01, then closed
    /// (`[MQTT-3.1.2-2]`).
    UnsupportedLevel(u8),
    /// Everything else — level 5, another protocol name, no CONNECT at all —
    /// is left to the MQTT 5.0 path, which serves level 5 and closes the
    /// rest without a reply (`[MQTT-3.1.2-1]`, `[MQTT-3.1.0-1]`).
    Other,
}

/// Classify the first frame of a connection by the protocol it names.
#[must_use]
pub fn opening(frame: &[u8]) -> Opening {
    let Some((&first, rest)) = frame.split_first() else {
        return Opening::Other;
    };
    if first >> 4 != PacketType::Connect as u8 {
        return Opening::Other;
    }
    let Ok((_remaining, len_bytes)) = decode_var_int(rest) else {
        return Opening::Other;
    };
    match rest.get(len_bytes..) {
        Some([0x00, 0x04, b'M', b'Q', b'T', b'T', 4, ..]) => Opening::V311,
        Some([0x00, 0x04, b'M', b'Q', b'T', b'T', level, ..]) if *level != 5 => {
            Opening::UnsupportedLevel(*level)
        }
        _ => Opening::Other,
    }
}

/// The length of the control packet at the front of `buf` once all of it has
/// arrived, `None` while bytes are missing (§2.2 fixed header).
///
/// # Errors
/// Returns [`CodecError::VarIntTooLong`] when the Remaining Length does not
/// end with its fourth byte (§2.2.3).
pub fn frame_length(buf: &[u8]) -> Result<Option<usize>, CodecError> {
    let Some((_first, rest)) = buf.split_first() else {
        return Ok(None);
    };
    match decode_var_int(rest) {
        Ok((remaining, len_bytes)) => {
            let total = 1 + len_bytes + remaining as usize;
            Ok((buf.len() >= total).then_some(total))
        }
        Err(CodecError::Underflow { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// §3.1.3.2 Will Topic and §3.1.3.3 Will Message with the Will `QoS` and
/// Will Retain of the Connect Flags (§3.1.2.6, §3.1.2.7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WillV311 {
    pub topic: String,
    pub payload: Bytes,
    pub qos: QoS,
    pub retain: bool,
}

/// §3.1 CONNECT in full. [`crate::packet::Connect`] stops at the client
/// identifier; a server also needs the Will, the user name and the password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectV311 {
    pub client_id: String,
    pub clean_session: bool,
    pub keep_alive_secs: u16,
    pub will: Option<WillV311>,
    pub username: Option<String>,
    pub password: Option<Bytes>,
}

impl ConnectV311 {
    /// The CONNECT in the broker's MQTT 5.0 terms.
    ///
    /// Clean Session 1 becomes Clean Start 1 without a Session Expiry
    /// Interval: any stored session is discarded and the new one ends with
    /// the connection (`[MQTT-3.1.2-6]`). Clean Session 0 becomes Clean
    /// Start 0 with Session Expiry Interval 0xFFFFFFFF, "the Session does
    /// not expire" (5.0 §3.1.2.11.2): the session is resumed or created,
    /// and stored after the disconnect (`[MQTT-3.1.2-4]`). The Will has no
    /// properties, so no Will Delay.
    ///
    /// # Errors
    /// Returns [`ReasonCode::ClientIdentifierNotValid`] — CONNACK return
    /// code 0x02, then the connection is closed — for a zero-length client
    /// identifier with Clean Session 0 (`[MQTT-3.1.3-8]`). With Clean
    /// Session 1 the broker assigns an identifier (`[MQTT-3.1.3-6]`).
    pub fn into_v5(self) -> Result<ConnectV5, ReasonCode> {
        if self.client_id.is_empty() && !self.clean_session {
            return Err(ReasonCode::ClientIdentifierNotValid);
        }
        let properties = if self.clean_session {
            vec![]
        } else {
            vec![Property::SessionExpiryInterval(u32::MAX)]
        };
        Ok(ConnectV5 {
            client_id: self.client_id,
            clean_start: self.clean_session,
            keep_alive_secs: self.keep_alive_secs,
            properties,
            will: self.will.map(|will| Will {
                topic: will.topic,
                payload: will.payload,
                qos: will.qos,
                retain: will.retain,
                properties: vec![],
            }),
            username: self.username,
            password: self.password,
        })
    }
}

/// Check the first frame of a 3.1.1 connection against §3.1 and read every
/// field of its CONNECT.
///
/// # Errors
/// Returns the [`Violation`] for which the server closes the connection
/// without sending a CONNACK (`[MQTT-3.1.4-1]`).
pub fn connect_packet(frame: &[u8]) -> Result<ConnectV311, Violation> {
    let (packet_type, flags, mut body) = split(frame)?;
    if packet_type != PacketType::Connect {
        return Err(Violation::NotConnect(packet_type));
    }
    reserved_flags(packet_type, flags)?;

    // §3.1.2 variable header.
    let name = string(&mut body)?;
    if name != "MQTT" {
        return Err(CodecError::BadProtocolName(name).into());
    }
    let header = take(&mut body, 4)?;
    let (level, connect_flags) = (header[0], header[1]);
    if level != 4 {
        return Err(CodecError::BadProtocolLevel(level).into());
    }
    if connect_flags & 0x01 != 0 {
        return Err(Violation::ReservedConnectFlag);
    }
    let has_will = connect_flags & 0x04 != 0;
    let will_qos = (connect_flags >> 3) & 0x03;
    let will_retain = connect_flags & 0x20 != 0;
    if will_qos == 3 || (!has_will && (will_qos != 0 || will_retain)) {
        return Err(Violation::WillFlags(connect_flags));
    }
    let has_username = connect_flags & 0x80 != 0;
    let has_password = connect_flags & 0x40 != 0;
    if has_password && !has_username {
        return Err(Violation::PasswordWithoutUserName);
    }

    // §3.1.3 payload: client identifier, Will Topic, Will Message, user
    // name, password — each present exactly when its flag is set
    // ([MQTT-3.1.3-1], [MQTT-3.1.2-9], [MQTT-3.1.2-19], [MQTT-3.1.2-21]).
    let client_id = string(&mut body)?;
    let will = if has_will {
        let topic = string(&mut body)?;
        if !valid_topic_name(&topic) {
            return Err(Violation::TopicName(topic));
        }
        let payload = Bytes::copy_from_slice(binary(&mut body)?);
        let qos = QoS::from_u8(will_qos).ok_or(CodecError::BadQoS(will_qos))?;
        Some(WillV311 {
            topic,
            payload,
            qos,
            retain: will_retain,
        })
    } else {
        None
    };
    let username = if has_username {
        Some(string(&mut body)?)
    } else {
        None
    };
    let password = if has_password {
        Some(Bytes::copy_from_slice(binary(&mut body)?))
    } else {
        None
    };
    // [MQTT-3.1.2-11], [MQTT-3.1.2-18], [MQTT-3.1.2-20]: nothing else.
    if !body.is_empty() {
        return Err(Violation::TrailingBytes(body.len()));
    }
    Ok(ConnectV311 {
        client_id,
        clean_session: connect_flags & 0x02 != 0,
        keep_alive_secs: u16::from_be_bytes([header[2], header[3]]),
        will,
        username,
        password,
    })
}

/// Check one frame from a connected 3.1.1 client and express its packet in
/// the broker's MQTT 5.0 terms.
///
/// The 5.0 packet has no properties and Reason Code 0x00. A subscription
/// gets the options 3.1.1 implies: retained messages are sent on every
/// SUBSCRIBE (`[MQTT-3.8.4-3]`), RETAIN is cleared on forwarding
/// (`[MQTT-3.3.1-9]`), and a client's own messages come back to it.
///
/// # Errors
/// Returns the [`Violation`] for which the server closes the connection:
/// a malformed packet, reserved bits, a second CONNECT, a packet only a
/// server sends, an invalid Topic Name or Topic Filter; and a SUBSCRIBE or
/// UNSUBSCRIBE with more than the 1024 topic filters of
/// [`DecodeLimits::DEFAULT`] ([`client_packet_within`] takes other limits).
pub fn client_packet(frame: &[u8]) -> Result<PacketV5, Violation> {
    client_packet_within(frame, DecodeLimits::DEFAULT)
}

/// [`client_packet`] for a server that takes no more than `limits` allow in
/// one packet.
///
/// 3.1.1 has no properties, so `limits.max_topic_filters` is the limit
/// that applies, to SUBSCRIBE and UNSUBSCRIBE. The standard sets no such
/// limit and has no return code for it; the server closes the connection
/// (§4.8).
///
/// # Errors
/// As [`client_packet`]; a packet above the limit is
/// [`Violation::Codec`] with [`CodecError::TooManyTopicFilters`].
pub fn client_packet_within(frame: &[u8], limits: DecodeLimits) -> Result<PacketV5, Violation> {
    let (packet_type, flags, body) = split(frame)?;
    reserved_flags(packet_type, flags)?;
    // §3.4-§3.7: the variable header is the packet identifier and there is
    // no payload. The lenient codec would skip a 5.0 Reason Code here.
    let acknowledgement = matches!(
        packet_type,
        PacketType::PubAck | PacketType::PubRec | PacketType::PubRel | PacketType::PubComp
    );
    if acknowledgement && body.len() != 2 {
        return Err(Violation::Length {
            packet: packet_type,
            remaining: body.len(),
        });
    }
    let (packet, _used) = decode_packet_within(frame, limits)?;
    let (reason_code, properties) = (ReasonCode::Success, vec![]);
    match packet {
        Packet::Connect(_) => Err(Violation::SecondConnect),
        Packet::ConnAck(_) | Packet::SubAck(_) | Packet::UnsubAck(_) | Packet::PingResp => {
            Err(Violation::ServerPacket(packet_type))
        }
        Packet::Publish(publish) => publish_v5(publish),
        Packet::Subscribe(subscribe) => subscribe_v5(subscribe),
        Packet::Unsubscribe(unsubscribe) => unsubscribe_v5(unsubscribe),
        Packet::PubAck(ack) => Ok(PacketV5::PubAck(PubAckV5 {
            packet_id: ack.packet_id,
            reason_code,
            properties,
        })),
        Packet::PubRec(ack) => Ok(PacketV5::PubRec(PubRecV5 {
            packet_id: ack.packet_id,
            reason_code,
            properties,
        })),
        Packet::PubRel(ack) => Ok(PacketV5::PubRel(PubRelV5 {
            packet_id: ack.packet_id,
            reason_code,
            properties,
        })),
        Packet::PubComp(ack) => Ok(PacketV5::PubComp(PubCompV5 {
            packet_id: ack.packet_id,
            reason_code,
            properties,
        })),
        Packet::PingReq => Ok(PacketV5::PingReq),
        // §3.14: a 3.1.1 DISCONNECT is always the normal one, which discards
        // the Will ([MQTT-3.14.4-3]).
        Packet::Disconnect => Ok(PacketV5::Disconnect(DisconnectV5 {
            reason_code,
            properties,
        })),
    }
}

/// §3.3 PUBLISH from a client.
fn publish_v5(publish: Publish) -> Result<PacketV5, Violation> {
    if publish.dup && publish.qos == QoS::AtMostOnce {
        return Err(Violation::DupAtQos0);
    }
    if publish.packet_id == Some(0) {
        return Err(Violation::ZeroPacketId(PacketType::Publish));
    }
    // [MQTT-3.3.2-2] no wildcards; [MQTT-4.7.3-1] at least one character.
    if !valid_topic_name(&publish.topic) {
        return Err(Violation::TopicName(publish.topic));
    }
    Ok(PacketV5::Publish(PublishV5 {
        topic: publish.topic,
        qos: publish.qos,
        retain: publish.retain,
        dup: publish.dup,
        packet_id: publish.packet_id,
        properties: vec![],
        payload: publish.payload,
    }))
}

/// §3.8 SUBSCRIBE.
fn subscribe_v5(subscribe: Subscribe) -> Result<PacketV5, Violation> {
    if subscribe.packet_id == 0 {
        return Err(Violation::ZeroPacketId(PacketType::Subscribe));
    }
    let mut subscriptions = Vec::with_capacity(subscribe.subscriptions.len());
    for subscription in subscribe.subscriptions {
        if !valid_topic_filter(&subscription.topic_filter) {
            return Err(Violation::TopicFilter(subscription.topic_filter));
        }
        subscriptions.push(SubscriptionV5 {
            topic_filter: subscription.topic_filter,
            qos: subscription.qos,
            no_local: false,
            retain_as_published: false,
            retain_handling: RetainHandling::SendOnSubscribe,
        });
    }
    Ok(PacketV5::Subscribe(SubscribeV5 {
        packet_id: subscribe.packet_id,
        properties: vec![],
        subscriptions,
    }))
}

/// §3.10 UNSUBSCRIBE.
fn unsubscribe_v5(unsubscribe: Unsubscribe) -> Result<PacketV5, Violation> {
    if unsubscribe.packet_id == 0 {
        return Err(Violation::ZeroPacketId(PacketType::Unsubscribe));
    }
    if let Some(filter) = unsubscribe
        .topic_filters
        .iter()
        .find(|filter| !valid_topic_filter(filter))
    {
        return Err(Violation::TopicFilter(filter.clone()));
    }
    Ok(PacketV5::Unsubscribe(UnsubscribeV5 {
        packet_id: unsubscribe.packet_id,
        properties: vec![],
        topic_filters: unsubscribe.topic_filters,
    }))
}

/// The packet type, the fixed-header flags and the body of the one control
/// packet that `frame` must hold, no more and no less (§2.2).
fn split(frame: &[u8]) -> Result<(PacketType, u8, &[u8]), Violation> {
    let Some((&first, rest)) = frame.split_first() else {
        return Err(CodecError::Underflow { needed: 2 }.into());
    };
    let packet_type =
        PacketType::from_u8(first >> 4).ok_or(CodecError::UnknownPacketType(first >> 4))?;
    let (remaining, len_bytes) = decode_var_int(rest)?;
    let body = &rest[len_bytes..];
    let remaining = remaining as usize;
    if body.len() < remaining {
        return Err(CodecError::Underflow {
            needed: remaining - body.len(),
        }
        .into());
    }
    if body.len() > remaining {
        return Err(Violation::TrailingBytes(body.len() - remaining));
    }
    Ok((packet_type, first & 0x0f, body))
}

/// §2.2.2 Table 2.2: bits 3-0 of the first byte are fixed for every packet
/// but PUBLISH (`[MQTT-2.2.2-1]`), and anything else closes the connection
/// (`[MQTT-2.2.2-2]`).
const fn reserved_flags(packet: PacketType, flags: u8) -> Result<(), Violation> {
    let expected = match packet {
        PacketType::Publish => return Ok(()),
        PacketType::PubRel | PacketType::Subscribe | PacketType::Unsubscribe => 0x02,
        _ => 0x00,
    };
    if flags == expected {
        Ok(())
    } else {
        Err(Violation::ReservedFlags { packet, flags })
    }
}

/// The next `n` bytes of `buf`.
const fn take<'a>(buf: &mut &'a [u8], n: usize) -> Result<&'a [u8], CodecError> {
    if buf.len() < n {
        return Err(CodecError::Underflow {
            needed: n - buf.len(),
        });
    }
    let (head, tail) = buf.split_at(n);
    *buf = tail;
    Ok(head)
}

/// A field with a two-byte length prefix (§3.1.3.3 Will Message, §3.1.3.5
/// password).
fn binary<'a>(buf: &mut &'a [u8]) -> Result<&'a [u8], CodecError> {
    let length = take(buf, 2)?;
    take(buf, usize::from(u16::from_be_bytes([length[0], length[1]])))
}

/// §1.5.3 UTF-8 encoded string: well-formed (`[MQTT-1.5.3-1]`) and without
/// U+0000 (`[MQTT-1.5.3-2]`).
fn string(buf: &mut &[u8]) -> Result<String, Violation> {
    let text = std::str::from_utf8(binary(buf)?).map_err(|_| CodecError::BadUtf8)?;
    if text.contains('\0') {
        return Err(Violation::NullCharacter);
    }
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// "MQTT", level 4: the first seven bytes of a 3.1.1 variable header.
    const MQTT_4: [u8; 7] = [0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04];

    /// A CONNECT with the given Connect Flags, keep alive 0x0102, client
    /// identifier "c" and `rest` as the remaining payload.
    fn connect(flags: u8, rest: &[u8]) -> Vec<u8> {
        let mut frame = vec![0x10, 0];
        frame.extend_from_slice(&MQTT_4);
        frame.extend_from_slice(&[flags, 0x01, 0x02, 0x00, 0x01, b'c']);
        frame.extend_from_slice(rest);
        frame[1] = u8::try_from(frame.len() - 2).unwrap_or(u8::MAX);
        frame
    }

    fn plain(client_id: &str, clean_session: bool) -> ConnectV311 {
        ConnectV311 {
            client_id: client_id.to_owned(),
            clean_session,
            keep_alive_secs: 0x0102,
            will: None,
            username: None,
            password: None,
        }
    }

    #[test]
    fn opening_is_decided_by_protocol_name_and_level() {
        let hello = |name: &[u8], level: u8| {
            let mut frame = vec![0x10, 0, 0x00, u8::try_from(name.len()).unwrap_or(0)];
            frame.extend_from_slice(name);
            frame.extend_from_slice(&[level, 0x02, 0x00, 0x00, 0x00, 0x00]);
            frame[1] = u8::try_from(frame.len() - 2).unwrap_or(u8::MAX);
            frame
        };
        assert_eq!(opening(&hello(b"MQTT", 4)), Opening::V311);
        assert_eq!(opening(&hello(b"MQTT", 5)), Opening::Other);
        for level in [0, 1, 2, 3, 6, 0x84, 0xff] {
            assert_eq!(
                opening(&hello(b"MQTT", level)),
                Opening::UnsupportedLevel(level)
            );
        }
        // Another protocol name is not this module's business, whatever the
        // level: MQTT 3.1 was "MQIsdp" at level 3.
        for name in [&b"MQIsdp"[..], b"mqtt", b"MQTTX", b"MQT", b""] {
            assert_eq!(opening(&hello(name, 3)), Opening::Other);
            assert_eq!(opening(&hello(name, 4)), Opening::Other);
        }
        // A CONNECT whose fixed-header flags are wrong is still a 3.1.1
        // opening; `connect_packet` refuses it.
        let mut flagged = hello(b"MQTT", 4);
        flagged[0] = 0x1f;
        assert_eq!(opening(&flagged), Opening::V311);
        // A two-byte Remaining Length in front of the protocol name.
        let mut long = vec![0x10, 0x80, 0x01];
        long.extend_from_slice(&MQTT_4);
        assert_eq!(opening(&long), Opening::V311);
    }

    #[test]
    fn opening_leaves_everything_that_is_not_a_connect_alone() {
        let frames: [&[u8]; 7] = [
            &[],
            &[0x10],
            // PINGREQ, and a PUBLISH whose body looks like a CONNECT's.
            &[0xc0, 0x00],
            &[0x30, 0x07, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04],
            // Cut short before the protocol level.
            &[0x10, 0x06, 0x00, 0x04, b'M', b'Q', b'T', b'T'],
            // A Remaining Length that never ends.
            &[
                0x10, 0xff, 0xff, 0xff, 0xff, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04,
            ],
            &[0x00, 0x00],
        ];
        for frame in frames {
            assert_eq!(opening(frame), Opening::Other, "{frame:02x?}");
        }
    }

    #[test]
    fn frame_length_waits_for_the_whole_packet() {
        let cases: [(&[u8], Option<usize>); 8] = [
            (&[], None),
            (&[0xc0], None),
            (&[0xc0, 0x00], Some(2)),
            (&[0xc0, 0x00, 0xd0], Some(2)),
            (&[0x40, 0x02, 0x00], None),
            (&[0x40, 0x02, 0x00, 0x07], Some(4)),
            // 128 bytes of body announce themselves in two bytes.
            (&[0x30, 0x80], None),
            (&[0x30, 0x80, 0x01, 0x00], None),
        ];
        for (buf, expected) in cases {
            assert_eq!(frame_length(buf), Ok(expected), "{buf:02x?}");
        }
        let mut whole = vec![0x30, 0x80, 0x01];
        whole.resize(3 + 128, 0);
        assert_eq!(frame_length(&whole), Ok(Some(131)));
        assert_eq!(
            frame_length(&[0x30, 0x80, 0x80, 0x80, 0x80, 0x01]),
            Err(CodecError::VarIntTooLong)
        );
    }

    #[test]
    fn connect_packet_reads_the_minimal_connect() -> TestResult {
        // §3.1: Clean Session, keep alive 0x0102, client identifier "c".
        let frame = [
            0x10, 0x0d, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0x02, 0x01, 0x02, 0x00, 0x01,
            b'c',
        ];
        assert_eq!(connect_packet(&frame)?, plain("c", true));
        assert_eq!(connect(0x02, &[]), frame);
        // Clean Session 0 and a zero-length client identifier are both
        // well-formed; refusing the pair is `into_v5`'s decision.
        let frame = [
            0x10, 0x0c, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0x00, 0x01, 0x02, 0x00, 0x00,
        ];
        assert_eq!(connect_packet(&frame)?, plain("", false));
        Ok(())
    }

    #[test]
    fn connect_packet_reads_will_user_name_and_password() -> TestResult {
        // Connect Flags 0xee: user name, password, Will Retain, Will QoS 1,
        // Will Flag, Clean Session. Payload in the order of §3.1.3.
        let rest = [
            0x00, 0x03, b'a', b'/', b'b', // Will Topic
            0x00, 0x02, 0x00, 0xff, // Will Message: any bytes
            0x00, 0x04, b'a', b'n', b'n', b'a', // user name
            0x00, 0x03, 0x01, 0x00, 0x02, // password: any bytes
        ];
        let expected = ConnectV311 {
            will: Some(WillV311 {
                topic: "a/b".to_owned(),
                payload: Bytes::from_static(&[0x00, 0xff]),
                qos: QoS::AtLeastOnce,
                retain: true,
            }),
            username: Some("anna".to_owned()),
            password: Some(Bytes::from_static(&[0x01, 0x00, 0x02])),
            ..plain("c", true)
        };
        assert_eq!(connect_packet(&connect(0xee, &rest))?, expected);

        // Will QoS 0 and 2 without retain, a zero-length Will Message, a
        // user name without a password.
        for (flags, qos) in [(0x06, QoS::AtMostOnce), (0x16, QoS::ExactlyOnce)] {
            let will = connect_packet(&connect(flags, &[0x00, 0x01, b't', 0x00, 0x00]))?.will;
            let expected = WillV311 {
                topic: "t".to_owned(),
                payload: Bytes::new(),
                qos,
                retain: false,
            };
            assert_eq!(will, Some(expected));
        }
        let named = connect_packet(&connect(0x82, &[0x00, 0x01, b'u']))?;
        assert_eq!(named.username.as_deref(), Some("u"));
        assert_eq!(named.password, None);
        Ok(())
    }

    #[test]
    fn connect_packet_refuses_what_section_3_1_forbids() {
        let will = [0x00, 0x01, b't', 0x00, 0x01, b'm'];
        let cases: Vec<(Vec<u8>, Violation)> = vec![
            // [MQTT-3.1.2-3]
            (connect(0x03, &[]), Violation::ReservedConnectFlag),
            // [MQTT-3.1.2-13], [MQTT-3.1.2-15], [MQTT-3.1.2-14]
            (connect(0x0a, &[]), Violation::WillFlags(0x0a)),
            (connect(0x12, &[]), Violation::WillFlags(0x12)),
            (connect(0x22, &[]), Violation::WillFlags(0x22)),
            (connect(0x1e, &will), Violation::WillFlags(0x1e)),
            // [MQTT-3.1.2-22]
            (
                connect(0x42, &[0x00, 0x01, b'p']),
                Violation::PasswordWithoutUserName,
            ),
            // [MQTT-3.1.2-9], [MQTT-3.1.2-19], [MQTT-3.1.2-21]: a flag
            // without its field.
            (
                connect(0x06, &[]),
                CodecError::Underflow { needed: 2 }.into(),
            ),
            (
                connect(0x06, &[0x00, 0x01, b't']),
                CodecError::Underflow { needed: 2 }.into(),
            ),
            (
                connect(0x82, &[]),
                CodecError::Underflow { needed: 2 }.into(),
            ),
            (
                connect(0xc2, &[0x00, 0x01, b'u']),
                CodecError::Underflow { needed: 2 }.into(),
            ),
            // [MQTT-3.1.2-11], [MQTT-3.1.2-18], [MQTT-3.1.2-20]: a field
            // without its flag.
            (connect(0x02, &will), Violation::TrailingBytes(6)),
            (
                connect(0x82, &[0x00, 0x01, b'u', 0x00, 0x01, b'p']),
                Violation::TrailingBytes(3),
            ),
            // [MQTT-4.7.1-1], [MQTT-4.7.3-1]: the Will Topic is a Topic Name.
            (
                connect(0x06, &[0x00, 0x01, b'#', 0x00, 0x00]),
                Violation::TopicName("#".to_owned()),
            ),
            (
                connect(0x06, &[0x00, 0x00, 0x00, 0x00]),
                Violation::TopicName(String::new()),
            ),
            // [MQTT-1.5.3-1], [MQTT-1.5.3-2] in the user name.
            (
                connect(0x82, &[0x00, 0x02, 0xc3, 0x28]),
                CodecError::BadUtf8.into(),
            ),
            (connect(0x82, &[0x00, 0x01, 0x00]), Violation::NullCharacter),
        ];
        for (frame, expected) in cases {
            assert_eq!(connect_packet(&frame), Err(expected), "{frame:02x?}");
        }
    }

    #[test]
    fn connect_packet_refuses_other_frames() {
        let mut flagged = connect(0x02, &[]);
        flagged[0] = 0x11;
        let mut level_5 = connect(0x02, &[]);
        level_5[8] = 5;
        let mut renamed = connect(0x02, &[]);
        renamed[7] = b't';
        let mut null_id = connect(0x02, &[]);
        null_id[14] = 0x00;
        let mut extra = connect(0x02, &[]);
        extra.push(0x00);
        let cases: Vec<(Vec<u8>, Violation)> = vec![
            // [MQTT-3.1.0-1]
            (vec![0xc0, 0x00], Violation::NotConnect(PacketType::PingReq)),
            // [MQTT-2.2.2-2]
            (
                flagged,
                Violation::ReservedFlags {
                    packet: PacketType::Connect,
                    flags: 1,
                },
            ),
            (level_5, CodecError::BadProtocolLevel(5).into()),
            (
                renamed,
                CodecError::BadProtocolName("MQTt".to_owned()).into(),
            ),
            (null_id, Violation::NullCharacter),
            // More bytes than the Remaining Length announces.
            (extra, Violation::TrailingBytes(1)),
            (vec![], CodecError::Underflow { needed: 2 }.into()),
            (
                vec![0x10, 0x0d, 0x00, 0x04],
                CodecError::Underflow { needed: 11 }.into(),
            ),
            (vec![0xf0, 0x00], CodecError::UnknownPacketType(15).into()),
        ];
        for (frame, expected) in cases {
            assert_eq!(connect_packet(&frame), Err(expected), "{frame:02x?}");
        }
    }

    #[test]
    fn clean_session_maps_onto_clean_start_and_session_expiry() {
        // [MQTT-3.1.2-6]: Clean Session 1 never leaves a session behind.
        let clean = ConnectV5 {
            client_id: "c".to_owned(),
            clean_start: true,
            keep_alive_secs: 0x0102,
            properties: vec![],
            will: None,
            username: None,
            password: None,
        };
        assert_eq!(plain("c", true).into_v5(), Ok(clean.clone()));
        // [MQTT-3.1.2-4]: Clean Session 0 resumes, and the session is kept.
        let stored = ConnectV5 {
            clean_start: false,
            properties: vec![Property::SessionExpiryInterval(0xffff_ffff)],
            ..clean.clone()
        };
        assert_eq!(plain("c", false).into_v5(), Ok(stored));
        // [MQTT-3.1.3-6]: the broker assigns an identifier; [MQTT-3.1.3-8]:
        // not without Clean Session 1.
        let unnamed = ConnectV5 {
            client_id: String::new(),
            ..clean
        };
        assert_eq!(plain("", true).into_v5(), Ok(unnamed));
        assert_eq!(
            plain("", false).into_v5(),
            Err(ReasonCode::ClientIdentifierNotValid)
        );
    }

    #[test]
    fn will_and_credentials_reach_the_broker_unchanged() -> TestResult {
        let connect = ConnectV311 {
            will: Some(WillV311 {
                topic: "gone/c".to_owned(),
                payload: Bytes::from_static(b"bye"),
                qos: QoS::ExactlyOnce,
                retain: true,
            }),
            username: Some("anna".to_owned()),
            password: Some(Bytes::from_static(b"secret")),
            ..plain("c", true)
        };
        let v5 = connect.into_v5().map_err(|code| format!("{code:?}"))?;
        let will = Will {
            topic: "gone/c".to_owned(),
            payload: Bytes::from_static(b"bye"),
            qos: QoS::ExactlyOnce,
            retain: true,
            properties: vec![],
        };
        assert_eq!(v5.will, Some(will));
        assert_eq!(v5.username.as_deref(), Some("anna"));
        assert_eq!(v5.password, Some(Bytes::from_static(b"secret")));
        Ok(())
    }

    #[test]
    fn client_packet_translates_publish_with_its_flags() -> TestResult {
        let publish = |qos, flags: (bool, bool), packet_id| {
            PacketV5::Publish(PublishV5 {
                topic: "a/b".to_owned(),
                qos,
                retain: flags.1,
                dup: flags.0,
                packet_id,
                properties: vec![],
                payload: Bytes::from_static(b"on"),
            })
        };
        // §3.3: topic name, packet identifier above QoS 0, payload.
        let cases: [(&[u8], PacketV5); 4] = [
            (
                &[0x30, 0x07, 0x00, 0x03, b'a', b'/', b'b', b'o', b'n'],
                publish(QoS::AtMostOnce, (false, false), None),
            ),
            (
                &[0x31, 0x07, 0x00, 0x03, b'a', b'/', b'b', b'o', b'n'],
                publish(QoS::AtMostOnce, (false, true), None),
            ),
            (
                &[
                    0x3a, 0x09, 0x00, 0x03, b'a', b'/', b'b', 0x12, 0x34, b'o', b'n',
                ],
                publish(QoS::AtLeastOnce, (true, false), Some(0x1234)),
            ),
            (
                &[
                    0x35, 0x09, 0x00, 0x03, b'a', b'/', b'b', 0x00, 0x01, b'o', b'n',
                ],
                publish(QoS::ExactlyOnce, (false, true), Some(1)),
            ),
        ];
        for (frame, expected) in cases {
            assert_eq!(client_packet(frame)?, expected, "{frame:02x?}");
        }
        Ok(())
    }

    #[test]
    fn client_packet_translates_acknowledgements_ping_and_disconnect() -> TestResult {
        let (packet_id, reason_code, properties) = (0x0102, ReasonCode::Success, vec![]);
        assert_eq!(
            client_packet(&[0x40, 0x02, 0x01, 0x02])?,
            PacketV5::PubAck(PubAckV5 {
                packet_id,
                reason_code,
                properties: properties.clone(),
            })
        );
        assert_eq!(
            client_packet(&[0x50, 0x02, 0x01, 0x02])?,
            PacketV5::PubRec(PubRecV5 {
                packet_id,
                reason_code,
                properties: properties.clone(),
            })
        );
        assert_eq!(
            client_packet(&[0x62, 0x02, 0x01, 0x02])?,
            PacketV5::PubRel(PubRelV5 {
                packet_id,
                reason_code,
                properties: properties.clone(),
            })
        );
        assert_eq!(
            client_packet(&[0x70, 0x02, 0x01, 0x02])?,
            PacketV5::PubComp(PubCompV5 {
                packet_id,
                reason_code,
                properties: properties.clone(),
            })
        );
        assert_eq!(client_packet(&[0xc0, 0x00])?, PacketV5::PingReq);
        // §3.14: the normal disconnection, which discards the Will.
        assert_eq!(
            client_packet(&[0xe0, 0x00])?,
            PacketV5::Disconnect(DisconnectV5 {
                reason_code,
                properties,
            })
        );
        Ok(())
    }

    #[test]
    fn client_packet_translates_subscribe_and_unsubscribe() -> TestResult {
        // §3.8: packet identifier 10, "a/+" at QoS 1 and "#" at QoS 2.
        let frame = [
            0x82, 0x0c, 0x00, 0x0a, 0x00, 0x03, b'a', b'/', b'+', 0x01, 0x00, 0x01, b'#', 0x02,
        ];
        let option = |filter: &str, qos| SubscriptionV5 {
            topic_filter: filter.to_owned(),
            qos,
            no_local: false,
            retain_as_published: false,
            retain_handling: RetainHandling::SendOnSubscribe,
        };
        assert_eq!(
            client_packet(&frame)?,
            PacketV5::Subscribe(SubscribeV5 {
                packet_id: 10,
                properties: vec![],
                subscriptions: vec![
                    option("a/+", QoS::AtLeastOnce),
                    option("#", QoS::ExactlyOnce)
                ],
            })
        );
        // §3.10: packet identifier 11, "a/+" and "$share/g/t".
        let mut frame = vec![
            0xa2, 0x13, 0x00, 0x0b, 0x00, 0x03, b'a', b'/', b'+', 0x00, 0x0a,
        ];
        frame.extend_from_slice(b"$share/g/t");
        assert_eq!(
            client_packet(&frame)?,
            PacketV5::Unsubscribe(UnsubscribeV5 {
                packet_id: 11,
                properties: vec![],
                topic_filters: vec!["a/+".to_owned(), "$share/g/t".to_owned()],
            })
        );
        Ok(())
    }

    /// `(frame, violation)` for packets a connected client must not send.
    fn violations() -> Vec<(Vec<u8>, Violation)> {
        let flags = |packet, flags| Violation::ReservedFlags { packet, flags };
        let filter = |filter: &str| Violation::TopicFilter(filter.to_owned());
        vec![
            // [MQTT-3.1.0-2]
            (connect(0x02, &[]), Violation::SecondConnect),
            // [MQTT-3.8.1-1], [MQTT-3.10.1-1], [MQTT-3.6.1-1]
            (
                vec![0x80, 0x06, 0x00, 0x01, 0x00, 0x01, b't', 0x00],
                flags(PacketType::Subscribe, 0),
            ),
            (
                vec![0xa0, 0x05, 0x00, 0x01, 0x00, 0x01, b't'],
                flags(PacketType::Unsubscribe, 0),
            ),
            (vec![0x60, 0x02, 0x00, 0x01], flags(PacketType::PubRel, 0)),
            // [MQTT-2.2.2-2], [MQTT-3.14.1-1]
            (vec![0x41, 0x02, 0x00, 0x01], flags(PacketType::PubAck, 1)),
            (vec![0x52, 0x02, 0x00, 0x01], flags(PacketType::PubRec, 2)),
            (vec![0x78, 0x02, 0x00, 0x01], flags(PacketType::PubComp, 8)),
            (vec![0xc8, 0x00], flags(PacketType::PingReq, 8)),
            (vec![0xe1, 0x00], flags(PacketType::Disconnect, 1)),
            // [MQTT-3.3.1-4], [MQTT-3.3.1-2]
            (
                vec![0x36, 0x05, 0x00, 0x01, b't', 0x00, 0x01],
                CodecError::BadQoS(3).into(),
            ),
            (vec![0x38, 0x03, 0x00, 0x01, b't'], Violation::DupAtQos0),
            // [MQTT-3.3.2-2], [MQTT-4.7.3-1], [MQTT-4.7.3-2], [MQTT-1.5.3-1]
            (
                vec![0x30, 0x05, 0x00, 0x03, b'a', b'/', b'+'],
                Violation::TopicName("a/+".to_owned()),
            ),
            (
                vec![0x30, 0x03, 0x00, 0x01, b'#'],
                Violation::TopicName("#".to_owned()),
            ),
            (
                vec![0x30, 0x02, 0x00, 0x00],
                Violation::TopicName(String::new()),
            ),
            (
                vec![0x30, 0x03, 0x00, 0x01, 0x00],
                Violation::TopicName("\0".to_owned()),
            ),
            (
                vec![0x30, 0x04, 0x00, 0x02, 0xc3, 0x28],
                CodecError::BadUtf8.into(),
            ),
            (
                vec![0x30, 0x05, 0x00, 0x03, 0xed, 0xa0, 0x80],
                CodecError::BadUtf8.into(),
            ),
            // [MQTT-2.3.1-1]
            (
                vec![0x32, 0x05, 0x00, 0x01, b't', 0x00, 0x00],
                Violation::ZeroPacketId(PacketType::Publish),
            ),
            (
                vec![0x82, 0x06, 0x00, 0x00, 0x00, 0x01, b't', 0x00],
                Violation::ZeroPacketId(PacketType::Subscribe),
            ),
            (
                vec![0xa2, 0x05, 0x00, 0x00, 0x00, 0x01, b't'],
                Violation::ZeroPacketId(PacketType::Unsubscribe),
            ),
            // [MQTT-3.8.3-3], [MQTT-3.10.3-2], [MQTT-3-8.3-4]
            (
                vec![0x82, 0x02, 0x00, 0x01],
                CodecError::EmptySubscription.into(),
            ),
            (
                vec![0xa2, 0x02, 0x00, 0x01],
                CodecError::EmptySubscription.into(),
            ),
            (
                vec![0x82, 0x06, 0x00, 0x01, 0x00, 0x01, b't', 0x03],
                CodecError::BadQoS(3).into(),
            ),
            (
                vec![0x82, 0x06, 0x00, 0x01, 0x00, 0x01, b't', 0x81],
                CodecError::BadQoS(0x81).into(),
            ),
            // [MQTT-4.7.1-2], [MQTT-4.7.1-3], [MQTT-4.7.3-1]
            (
                vec![
                    0x82, 0x0a, 0x00, 0x01, 0x00, 0x05, b'a', b'/', b'#', b'/', b'b', 0x00,
                ],
                filter("a/#/b"),
            ),
            (
                vec![0x82, 0x07, 0x00, 0x01, 0x00, 0x02, b'a', b'+', 0x00],
                filter("a+"),
            ),
            (vec![0x82, 0x05, 0x00, 0x01, 0x00, 0x00, 0x00], filter("")),
            (
                vec![0xa2, 0x06, 0x00, 0x01, 0x00, 0x02, b'a', b'#'],
                filter("a#"),
            ),
        ]
    }

    #[test]
    fn client_packet_refuses_protocol_violations() {
        for (frame, expected) in violations() {
            assert_eq!(client_packet(&frame), Err(expected), "{frame:02x?}");
        }
    }

    #[test]
    fn client_packet_refuses_frames_of_the_wrong_shape() {
        let server = Violation::ServerPacket;
        let length = |packet, remaining| Violation::Length { packet, remaining };
        let cases: [(&[u8], Violation); 16] = [
            // Packets only a server sends (§2.2.1 Table 2.1).
            (&[0x20, 0x02, 0x00, 0x00], server(PacketType::ConnAck)),
            (&[0x90, 0x03, 0x00, 0x01, 0x00], server(PacketType::SubAck)),
            (&[0xb0, 0x02, 0x00, 0x01], server(PacketType::UnsubAck)),
            (&[0xd0, 0x00], server(PacketType::PingResp)),
            // Reserved packet types.
            (&[0x00, 0x00], CodecError::UnknownPacketType(0).into()),
            (&[0xf0, 0x00], CodecError::UnknownPacketType(15).into()),
            // §3.4-§3.7: an MQTT 5.0 Reason Code (and property length) is
            // not part of a 3.1.1 acknowledgement.
            (
                &[0x40, 0x03, 0x00, 0x01, 0x00],
                length(PacketType::PubAck, 3),
            ),
            (
                &[0x50, 0x04, 0x00, 0x01, 0x10, 0x00],
                length(PacketType::PubRec, 4),
            ),
            (
                &[0x62, 0x03, 0x00, 0x01, 0x92],
                length(PacketType::PubRel, 3),
            ),
            (&[0x70, 0x01, 0x00], length(PacketType::PubComp, 1)),
            // §3.12, §3.14: no body.
            (&[0xc0, 0x01, 0x00], CodecError::UnexpectedPayload.into()),
            (
                &[0xe0, 0x02, 0x00, 0x00],
                CodecError::UnexpectedPayload.into(),
            ),
            // Not exactly one packet.
            (&[], CodecError::Underflow { needed: 2 }.into()),
            (
                &[0x40, 0x02, 0x00],
                CodecError::Underflow { needed: 1 }.into(),
            ),
            (&[0xc0, 0x00, 0xc0, 0x00], Violation::TrailingBytes(2)),
            (
                &[0x30, 0xff, 0xff, 0xff, 0xff],
                CodecError::VarIntTooLong.into(),
            ),
        ];
        for (frame, expected) in cases {
            assert_eq!(client_packet(frame), Err(expected), "{frame:02x?}");
        }
    }

    #[test]
    fn violations_name_the_rule_they_enforce() {
        let cases = [
            (
                Violation::ReservedFlags {
                    packet: PacketType::Subscribe,
                    flags: 0,
                },
                "Subscribe with reserved fixed-header flags 0x0 [MQTT-2.2.2-2]",
            ),
            (Violation::SecondConnect, "a second CONNECT [MQTT-3.1.0-2]"),
            (
                Violation::Codec(CodecError::BadQoS(3)),
                "unknown QoS value 3",
            ),
            (
                Violation::TopicName("a/#".to_owned()),
                "\"a/#\" is not a Topic Name [MQTT-4.7.1-1] [MQTT-4.7.3-1]",
            ),
        ];
        for (violation, text) in cases {
            assert_eq!(violation.to_string(), text);
        }
    }
}
