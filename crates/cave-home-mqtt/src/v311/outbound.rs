//! What a 3.1.1 client is sent: the broker's MQTT 5.0 packets in 3.1.1
//! form, and what happens to the parts 3.1.1 cannot carry.

use crate::broker::topic::valid_topic_name;
use crate::codec::encode_packet;
use crate::packet::{
    ConnAck, ConnAckReturnCode, Packet, PubAck, PubComp, PubRec, PubRel, Publish, QoS, SubAck,
    SubAckReturnCode, UnsubAck,
};
use crate::v5::packet::{PacketV5, PublishV5};
use crate::v5::reason::ReasonCode;
use bytes::BytesMut;

/// What a 3.1.1 connection does with a packet the broker addressed to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outbound {
    /// Send this packet.
    Packet(Packet),
    /// 3.1.1 cannot say it: close the Network Connection without a packet.
    Close,
}

/// The 3.1.1 form of a packet from the broker.
///
/// Properties are dropped from every packet, and with them Reason Strings,
/// User Properties, Subscription Identifiers and the Assigned Client
/// Identifier. Reason Codes are reduced to what 3.1.1 has:
///
/// * CONNACK — a return code from [`connack_return_code`], or
///   [`Outbound::Close`] when none applies (`[MQTT-3.2.2-6]`). Session
///   Present is 0 with any return code but 0 (`[MQTT-3.2.2-4]`).
/// * PUBACK, PUBREC, PUBREL, PUBCOMP, UNSUBACK — the packet identifier. A
///   refused PUBLISH is acknowledged like an accepted one, which is what
///   `[MQTT-3.3.5-2]` asks for.
/// * SUBACK — one return code per Reason Code, from [`suback_return_code`].
/// * PUBLISH — topic name, flags, packet identifier and payload. Without a
///   Topic Name of 1 to 65,535 bytes free of wildcards (a 5.0 Topic Alias
///   that was not resolved leaves it empty), or without a non-zero packet
///   identifier above `QoS` 0, the answer is [`Outbound::Close`].
/// * DISCONNECT and AUTH from the server do not exist in 3.1.1, and the
///   remaining packets are a client's to send: [`Outbound::Close`].
#[must_use]
pub fn server_packet(packet: &PacketV5) -> Outbound {
    let packet = match packet {
        PacketV5::ConnAck(ack) => {
            let Some(return_code) = connack_return_code(ack.reason_code) else {
                return Outbound::Close;
            };
            Packet::ConnAck(ConnAck {
                session_present: ack.session_present && return_code == ConnAckReturnCode::Accepted,
                return_code,
            })
        }
        PacketV5::Publish(publish) => return publish_v311(publish),
        PacketV5::PubAck(ack) => Packet::PubAck(PubAck {
            packet_id: ack.packet_id,
        }),
        PacketV5::PubRec(ack) => Packet::PubRec(PubRec {
            packet_id: ack.packet_id,
        }),
        PacketV5::PubRel(ack) => Packet::PubRel(PubRel {
            packet_id: ack.packet_id,
        }),
        PacketV5::PubComp(ack) => Packet::PubComp(PubComp {
            packet_id: ack.packet_id,
        }),
        PacketV5::SubAck(ack) => Packet::SubAck(SubAck {
            packet_id: ack.packet_id,
            return_codes: ack
                .reason_codes
                .iter()
                .map(|reason| suback_return_code(*reason))
                .collect(),
        }),
        PacketV5::UnsubAck(ack) => Packet::UnsubAck(UnsubAck {
            packet_id: ack.packet_id,
        }),
        PacketV5::PingResp => Packet::PingResp,
        PacketV5::Disconnect(_)
        | PacketV5::Auth(_)
        | PacketV5::Connect(_)
        | PacketV5::Subscribe(_)
        | PacketV5::Unsubscribe(_)
        | PacketV5::PingReq => return Outbound::Close,
    };
    Outbound::Packet(packet)
}

/// The bytes a 3.1.1 client is sent for a packet from the broker.
///
/// `None` when the connection is to be closed instead: [`Outbound::Close`], or
/// a packet longer than a Remaining Length can express (§2.2.3).
#[must_use]
pub fn server_frame(packet: &PacketV5) -> Option<BytesMut> {
    match server_packet(packet) {
        Outbound::Packet(packet) => encode_packet(&packet).ok(),
        Outbound::Close => None,
    }
}

/// §3.2.2.3 Table 3.1: the CONNACK return code for a 5.0 Reason Code.
///
/// `None` when "none of the return codes ... are deemed applicable" and the
/// connection is closed without a CONNACK (`[MQTT-3.2.2-6]`).
///
/// | 5.0 Reason Code                                         | 3.1.1 return code            |
/// |---------------------------------------------------------|------------------------------|
/// | 0x00 Success                                            | 0x00 accepted                |
/// | 0x84 Unsupported Protocol Version                       | 0x01 unacceptable protocol version |
/// | 0x85 Client Identifier not valid                        | 0x02 identifier rejected     |
/// | 0x88 Server unavailable, 0x89 Server busy               | 0x03 server unavailable      |
/// | 0x86 Bad User Name or Password                          | 0x04 bad user name or password |
/// | 0x87 Not authorized, 0x8A Banned, 0x8C Bad authentication method | 0x05 not authorized |
/// | anything else                                           | none                         |
#[must_use]
pub const fn connack_return_code(reason: ReasonCode) -> Option<ConnAckReturnCode> {
    Some(match reason {
        ReasonCode::Success => ConnAckReturnCode::Accepted,
        ReasonCode::UnsupportedProtocolVersion => ConnAckReturnCode::UnacceptableProtocolVersion,
        ReasonCode::ClientIdentifierNotValid => ConnAckReturnCode::IdentifierRejected,
        ReasonCode::ServerUnavailable | ReasonCode::ServerBusy => {
            ConnAckReturnCode::ServerUnavailable
        }
        ReasonCode::BadUserNameOrPassword => ConnAckReturnCode::BadUsernameOrPassword,
        ReasonCode::NotAuthorized | ReasonCode::Banned | ReasonCode::BadAuthenticationMethod => {
            ConnAckReturnCode::NotAuthorized
        }
        _ => return None,
    })
}

/// §3.9.3: the SUBACK return code for a 5.0 SUBACK Reason Code — the granted
/// `QoS` for 0x00, 0x01 and 0x02, and 0x80 (failure) for every other code;
/// nothing else may be sent (`[MQTT-3.9.3-2]`).
#[must_use]
pub const fn suback_return_code(reason: ReasonCode) -> SubAckReturnCode {
    match reason {
        ReasonCode::Success => SubAckReturnCode::MaxQoS0,
        ReasonCode::GrantedQoS1 => SubAckReturnCode::MaxQoS1,
        ReasonCode::GrantedQoS2 => SubAckReturnCode::MaxQoS2,
        _ => SubAckReturnCode::Failure,
    }
}

/// §3.3 PUBLISH to a client.
fn publish_v311(publish: &PublishV5) -> Outbound {
    // [MQTT-3.3.2-2], [MQTT-4.7.3-1], [MQTT-4.7.3-3]: the lenient encoder
    // would write an empty or an over-long topic name as it is.
    if !valid_topic_name(&publish.topic) || u16::try_from(publish.topic.len()).is_err() {
        return Outbound::Close;
    }
    let at_most_once = publish.qos == QoS::AtMostOnce;
    // §3.3.2.2, [MQTT-2.3.1-1], [MQTT-2.3.1-5]
    let packet_id = match publish.packet_id {
        _ if at_most_once => None,
        Some(id) if id != 0 => Some(id),
        _ => return Outbound::Close,
    };
    Outbound::Packet(Packet::Publish(Publish {
        topic: publish.topic.clone(),
        qos: publish.qos,
        retain: publish.retain,
        // [MQTT-3.3.1-2]
        dup: publish.dup && !at_most_once,
        packet_id,
        payload: publish.payload.clone(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v5::packet::{
        AuthV5, ConnAckV5, ConnectV5, DisconnectV5, PubAckV5, PubCompV5, PubRecV5, PubRelV5,
        SubAckV5, SubscribeV5, UnsubAckV5, UnsubscribeV5,
    };
    use crate::v5::property::Property;
    use bytes::Bytes;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The bytes written for `packet`; a closed connection is an error.
    fn frame(packet: &PacketV5) -> Result<Vec<u8>, String> {
        server_frame(packet)
            .map(|bytes| bytes.to_vec())
            .ok_or_else(|| format!("no 3.1.1 form of {packet:?}"))
    }

    fn connack(session_present: bool, reason_code: ReasonCode) -> PacketV5 {
        PacketV5::ConnAck(ConnAckV5 {
            session_present,
            reason_code,
            properties: vec![Property::AssignedClientIdentifier("auto-1".to_owned())],
        })
    }

    fn publish(topic: &str, qos: QoS, packet_id: Option<u16>) -> PublishV5 {
        PublishV5 {
            topic: topic.to_owned(),
            qos,
            retain: false,
            dup: false,
            packet_id,
            properties: vec![],
            payload: Bytes::from_static(b"on"),
        }
    }

    #[test]
    fn connack_return_codes_follow_the_table() {
        use ConnAckReturnCode as Code;
        let mapped = [
            (0x00, Code::Accepted),
            (0x84, Code::UnacceptableProtocolVersion),
            (0x85, Code::IdentifierRejected),
            (0x88, Code::ServerUnavailable),
            (0x89, Code::ServerUnavailable),
            (0x86, Code::BadUsernameOrPassword),
            (0x87, Code::NotAuthorized),
            (0x8a, Code::NotAuthorized),
            (0x8c, Code::NotAuthorized),
        ];
        // Every Reason Code the 5.0 specification assigns, in any packet.
        let mut assigned = 0;
        for byte in 0..=u8::MAX {
            let Some(reason) = ReasonCode::from_u8(byte) else {
                continue;
            };
            assigned += 1;
            let expected = mapped
                .iter()
                .find(|(mapped_byte, _)| *mapped_byte == byte)
                .map(|(_, code)| *code);
            assert_eq!(connack_return_code(reason), expected, "0x{byte:02x}");
        }
        assert_eq!(assigned, 43);
    }

    #[test]
    fn suback_return_codes_are_granted_qos_or_failure() {
        for byte in 0..=u8::MAX {
            let Some(reason) = ReasonCode::from_u8(byte) else {
                continue;
            };
            let expected = match byte {
                0x00 => SubAckReturnCode::MaxQoS0,
                0x01 => SubAckReturnCode::MaxQoS1,
                0x02 => SubAckReturnCode::MaxQoS2,
                _ => SubAckReturnCode::Failure,
            };
            assert_eq!(suback_return_code(reason), expected, "0x{byte:02x}");
        }
    }

    #[test]
    fn connack_is_two_bytes_of_flags_and_return_code() -> TestResult {
        // §3.2: Session Present in bit 0 of the flags; no properties.
        let accepted = connack(false, ReasonCode::Success);
        assert_eq!(frame(&accepted)?, [0x20, 0x02, 0x00, 0x00]);
        let resumed = connack(true, ReasonCode::Success);
        assert_eq!(frame(&resumed)?, [0x20, 0x02, 0x01, 0x00]);
        // [MQTT-3.2.2-4]: Session Present 0 with a non-zero return code.
        let refused = connack(true, ReasonCode::BadUserNameOrPassword);
        assert_eq!(frame(&refused)?, [0x20, 0x02, 0x00, 0x04]);
        let version = connack(false, ReasonCode::UnsupportedProtocolVersion);
        assert_eq!(frame(&version)?, [0x20, 0x02, 0x00, 0x01]);
        let identifier = connack(false, ReasonCode::ClientIdentifierNotValid);
        assert_eq!(frame(&identifier)?, [0x20, 0x02, 0x00, 0x02]);
        let unavailable = connack(false, ReasonCode::ServerUnavailable);
        assert_eq!(frame(&unavailable)?, [0x20, 0x02, 0x00, 0x03]);
        let unauthorized = connack(false, ReasonCode::NotAuthorized);
        assert_eq!(frame(&unauthorized)?, [0x20, 0x02, 0x00, 0x05]);
        // [MQTT-3.2.2-6]: no applicable return code, no CONNACK.
        for reason in [ReasonCode::QuotaExceeded, ReasonCode::UseAnotherServer] {
            assert_eq!(server_packet(&connack(false, reason)), Outbound::Close);
        }
        Ok(())
    }

    #[test]
    fn publish_loses_its_properties_and_nothing_else() -> TestResult {
        let mut message = publish("a/b", QoS::AtLeastOnce, Some(0x1234));
        message.properties = vec![
            Property::PayloadFormatIndicator(1),
            Property::MessageExpiryInterval(60),
            Property::TopicAlias(3),
            Property::ResponseTopic("reply".to_owned()),
            Property::CorrelationData(Bytes::from_static(b"\x01")),
            Property::SubscriptionIdentifier(7),
            Property::ContentType("text/plain".to_owned()),
            Property::UserProperty("k".to_owned(), "v".to_owned()),
        ];
        // §3.3: topic name, packet identifier, payload.
        assert_eq!(
            frame(&PacketV5::Publish(message.clone()))?,
            [
                0x32, 0x09, 0x00, 0x03, b'a', b'/', b'b', 0x12, 0x34, b'o', b'n'
            ]
        );
        // DUP, QoS 2 and RETAIN in the first byte.
        message.qos = QoS::ExactlyOnce;
        message.dup = true;
        message.retain = true;
        assert_eq!(
            frame(&PacketV5::Publish(message))?,
            [
                0x3d, 0x09, 0x00, 0x03, b'a', b'/', b'b', 0x12, 0x34, b'o', b'n'
            ]
        );
        // QoS 0: no packet identifier ([MQTT-2.3.1-5]) and DUP 0
        // ([MQTT-3.3.1-2]), whatever the broker's packet says.
        let mut at_most_once = publish("a/b", QoS::AtMostOnce, Some(9));
        at_most_once.dup = true;
        assert_eq!(
            frame(&PacketV5::Publish(at_most_once))?,
            [0x30, 0x07, 0x00, 0x03, b'a', b'/', b'b', b'o', b'n']
        );
        Ok(())
    }

    #[test]
    fn acknowledgements_keep_only_the_packet_identifier() -> TestResult {
        // A refused PUBLISH is acknowledged like any other ([MQTT-3.3.5-2]).
        let (packet_id, reason_code) = (0x0102, ReasonCode::NotAuthorized);
        let properties = vec![Property::ReasonString("no".to_owned())];
        let acknowledged = PacketV5::PubAck(PubAckV5 {
            packet_id,
            reason_code,
            properties: properties.clone(),
        });
        assert_eq!(frame(&acknowledged)?, [0x40, 0x02, 0x01, 0x02]);
        let received = PacketV5::PubRec(PubRecV5 {
            packet_id,
            reason_code,
            properties: properties.clone(),
        });
        assert_eq!(frame(&received)?, [0x50, 0x02, 0x01, 0x02]);
        // §3.6.1: PUBREL has the reserved flags 0010.
        let released = PacketV5::PubRel(PubRelV5 {
            packet_id,
            reason_code: ReasonCode::PacketIdentifierNotFound,
            properties: properties.clone(),
        });
        assert_eq!(frame(&released)?, [0x62, 0x02, 0x01, 0x02]);
        let completed = PacketV5::PubComp(PubCompV5 {
            packet_id,
            reason_code: ReasonCode::PacketIdentifierNotFound,
            properties: properties.clone(),
        });
        assert_eq!(frame(&completed)?, [0x70, 0x02, 0x01, 0x02]);
        // §3.11: the per-filter Reason Codes of 5.0 have no place.
        let unsubscribed = PacketV5::UnsubAck(UnsubAckV5 {
            packet_id,
            properties,
            reason_codes: vec![ReasonCode::Success, ReasonCode::NoSubscriptionExisted],
        });
        assert_eq!(frame(&unsubscribed)?, [0xb0, 0x02, 0x01, 0x02]);
        assert_eq!(frame(&PacketV5::PingResp)?, [0xd0, 0x00]);
        Ok(())
    }

    #[test]
    fn suback_keeps_one_return_code_per_filter_in_order() -> TestResult {
        let suback = PacketV5::SubAck(SubAckV5 {
            packet_id: 0x0a0b,
            properties: vec![Property::ReasonString("partly".to_owned())],
            reason_codes: vec![
                ReasonCode::Success,
                ReasonCode::NotAuthorized,
                ReasonCode::GrantedQoS2,
                ReasonCode::GrantedQoS1,
                ReasonCode::TopicFilterInvalid,
                ReasonCode::SharedSubscriptionsNotSupported,
            ],
        });
        // §3.9 [MQTT-3.9.3-1]
        assert_eq!(
            frame(&suback)?,
            [0x90, 0x08, 0x0a, 0x0b, 0x00, 0x80, 0x02, 0x01, 0x80, 0x80]
        );
        Ok(())
    }

    #[test]
    fn a_publish_3_1_1_cannot_carry_closes_the_connection() {
        let unsendable = [
            // A 5.0 Topic Alias in place of the topic name.
            PublishV5 {
                properties: vec![Property::TopicAlias(1)],
                ..publish("", QoS::AtMostOnce, None)
            },
            // [MQTT-3.3.2-2]
            publish("a/#", QoS::AtMostOnce, None),
            publish("+", QoS::AtMostOnce, None),
            // [MQTT-4.7.3-3]: one byte more than a length prefix can say.
            publish(&"t".repeat(65_536), QoS::AtMostOnce, None),
            // [MQTT-2.3.1-1]
            publish("t", QoS::AtLeastOnce, None),
            publish("t", QoS::ExactlyOnce, Some(0)),
        ];
        for message in unsendable {
            let packet = PacketV5::Publish(message);
            assert_eq!(server_packet(&packet), Outbound::Close);
            assert_eq!(server_frame(&packet), None);
        }
        // The longest topic name there is still goes out.
        let longest = PacketV5::Publish(publish(&"t".repeat(65_535), QoS::AtMostOnce, None));
        assert_eq!(
            server_frame(&longest).map(|bytes| bytes.len()),
            Some(65_543)
        );
    }

    #[test]
    fn packets_3_1_1_does_not_have_close_the_connection() {
        let properties = vec![];
        let unsendable = [
            // 5.0 §3.14: a server-sent DISCONNECT, whatever its Reason Code.
            PacketV5::Disconnect(DisconnectV5 {
                reason_code: ReasonCode::SessionTakenOver,
                properties: vec![Property::ReasonString("taken over".to_owned())],
            }),
            PacketV5::Disconnect(DisconnectV5 {
                reason_code: ReasonCode::Success,
                properties: properties.clone(),
            }),
            // 5.0 §3.15
            PacketV5::Auth(AuthV5 {
                reason_code: ReasonCode::ContinueAuthentication,
                properties: properties.clone(),
            }),
            // Packets a server never sends.
            PacketV5::Connect(ConnectV5 {
                client_id: "c".to_owned(),
                clean_start: true,
                keep_alive_secs: 0,
                properties: properties.clone(),
                will: None,
                username: None,
                password: None,
            }),
            PacketV5::Subscribe(SubscribeV5 {
                packet_id: 1,
                properties: properties.clone(),
                subscriptions: vec![],
            }),
            PacketV5::Unsubscribe(UnsubscribeV5 {
                packet_id: 1,
                properties,
                topic_filters: vec![],
            }),
            PacketV5::PingReq,
        ];
        for packet in unsendable {
            assert_eq!(server_packet(&packet), Outbound::Close, "{packet:?}");
            assert_eq!(server_frame(&packet), None, "{packet:?}");
        }
    }
}
