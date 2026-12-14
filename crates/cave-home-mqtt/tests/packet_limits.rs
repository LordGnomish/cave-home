//! How much of what repeats the decoders take in one control packet.
//!
//! Neither standard limits how many properties a property block holds (5.0
//! §2.2.2) or how many topic filters a SUBSCRIBE or an UNSUBSCRIBE lists
//! (5.0 §3.8.3, §3.10.3; 3.1.1 §3.8.3, §3.10.3); the size of a packet is
//! the only bound they give. The decoders have limits of their own: 256
//! properties in one property block, 1024 topic filters in one packet. The
//! frames are written out in bytes from the packet layouts of the two
//! standards: "5.0" is the OASIS Standard "MQTT Version 5.0" (7 March 2019),
//! "3.1.1" the OASIS Standard "MQTT Version 3.1.1" (29 October 2014).

use cave_home_mqtt::codec::{CodecError, decode_packet, decode_packet_within};
use cave_home_mqtt::limits::{DEFAULT_MAX_PROPERTIES, DEFAULT_MAX_TOPIC_FILTERS, DecodeLimits};
use cave_home_mqtt::packet::Packet;
use cave_home_mqtt::v5::packet::PacketV5;
use cave_home_mqtt::v5::{
    Error, PropertyBlock, decode_properties, decode_properties_of, decode_properties_within,
    decode_v5, decode_v5_within,
};
use cave_home_mqtt::v311::{Violation, client_packet, client_packet_within};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The most properties the decoders take in one property block.
const PROPERTIES: usize = 256;

/// The most topic filters they take in one SUBSCRIBE or UNSUBSCRIBE.
const FILTERS: usize = 1024;

/// A User Property with an empty name and an empty value (5.0 §1.5.7), the
/// shortest property that may repeat in every packet.
const USER_PROPERTY: &[u8] = &[0x26, 0x00, 0x00, 0x00, 0x00];

/// A Subscription Identifier with the value 1; it may repeat in a PUBLISH
/// (5.0 §3.3.2.3.8).
const SUBSCRIPTION_IDENTIFIER: &[u8] = &[0x0b, 0x01];

/// A User Property whose name is one byte that is not UTF-8.
const ILL_FORMED_PROPERTY: &[u8] = &[0x26, 0x00, 0x01, 0xff, 0x00, 0x00];

/// The topic filter "t" (a two-byte length, then the bytes).
const FILTER: &[u8] = &[0x00, 0x01, b't'];

/// A topic filter of one byte that is not UTF-8.
const ILL_FORMED_FILTER: &[u8] = &[0x00, 0x01, 0xff];

/// A Variable Byte Integer (5.0 §1.5.5, 3.1.1 §2.2.3).
fn variable_byte_integer(value: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut left = value;
    loop {
        let digit = u8::try_from(left % 128).unwrap_or(0);
        left /= 128;
        out.push(if left > 0 { digit | 0x80 } else { digit });
        if left == 0 {
            return out;
        }
    }
}

/// A control packet: the first header byte, the Remaining Length, the body.
fn packet(first: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    out.extend(variable_byte_integer(body.len()));
    out.extend_from_slice(body);
    out
}

/// A property block (5.0 §2.2.2): the Property Length, then the properties.
fn block(properties: &[u8]) -> Vec<u8> {
    let mut out = variable_byte_integer(properties.len());
    out.extend_from_slice(properties);
    out
}

/// 5.0 §3.1: a CONNECT of the client "c" with Clean Start around the
/// property block `properties`; with `will_properties`, a Will with those
/// Will Properties, the Will Topic "t" and an empty Will Payload.
fn v5_connect(properties: &[u8], will_properties: Option<&[u8]>) -> Vec<u8> {
    let flags = if will_properties.is_some() {
        0x06
    } else {
        0x02
    };
    let mut body = vec![0x00, 0x04, b'M', b'Q', b'T', b'T', 0x05, flags, 0x00, 0x00];
    body.extend(block(properties));
    body.extend_from_slice(&[0x00, 0x01, b'c']);
    if let Some(will_properties) = will_properties {
        body.extend(block(will_properties));
        body.extend_from_slice(FILTER);
        body.extend_from_slice(&[0x00, 0x00]);
    }
    packet(0x10, &body)
}

/// 5.0 §3.3: a PUBLISH at `QoS` 0 to the topic "t" around the property block
/// `properties`, with the payload "p".
fn v5_publish(properties: &[u8]) -> Vec<u8> {
    packet(0x30, &[FILTER, &block(properties), b"p"].concat())
}

/// 5.0 §3.8: a SUBSCRIBE with packet identifier 1 around the property block
/// `properties`; `filters` are topic filters, each followed here by the
/// Subscription Options 0.
fn v5_subscribe(properties: &[u8], filters: &[&[u8]]) -> Vec<u8> {
    let mut body = vec![0x00, 0x01];
    body.extend(block(properties));
    for filter in filters {
        body.extend_from_slice(filter);
        body.push(0x00);
    }
    packet(0x82, &body)
}

/// 5.0 §3.10: an UNSUBSCRIBE with packet identifier 1 and no properties.
fn v5_unsubscribe(filters: &[&[u8]]) -> Vec<u8> {
    packet(0xa2, &[&[0x00, 0x01, 0x00][..], &filters.concat()].concat())
}

/// 3.1.1 §3.8: a SUBSCRIBE with packet identifier 1; each topic filter is
/// followed by the requested `QoS` 0.
fn v311_subscribe(filters: &[&[u8]]) -> Vec<u8> {
    let mut body = vec![0x00, 0x01];
    for filter in filters {
        body.extend_from_slice(filter);
        body.push(0x00);
    }
    packet(0x82, &body)
}

/// 3.1.1 §3.10: an UNSUBSCRIBE with packet identifier 1.
fn v311_unsubscribe(filters: &[&[u8]]) -> Vec<u8> {
    packet(0xa2, &[&[0x00, 0x01][..], &filters.concat()].concat())
}

/// How many properties the property block of a decoded packet holds.
fn properties_of(frame: &[u8]) -> Result<usize, Error> {
    Ok(match decode_v5(frame)?.0 {
        PacketV5::Connect(connect) => connect.properties.len(),
        PacketV5::Publish(publish) => publish.properties.len(),
        PacketV5::Subscribe(subscribe) => subscribe.properties.len(),
        _ => 0,
    })
}

// ---- properties ---------------------------------------------------------------------

#[test]
fn property_blocks_of_256_properties_are_decoded() -> TestResult {
    let user_properties = USER_PROPERTY.repeat(PROPERTIES);
    assert_eq!(properties_of(&v5_connect(&user_properties, None))?, 256);
    assert_eq!(properties_of(&v5_publish(&user_properties))?, 256);
    let identifiers = SUBSCRIPTION_IDENTIFIER.repeat(PROPERTIES);
    assert_eq!(properties_of(&v5_publish(&identifiers))?, 256);
    // 255 User Properties and the one Subscription Identifier of a
    // SUBSCRIBE.
    let mixed = [
        &USER_PROPERTY.repeat(PROPERTIES - 1)[..],
        SUBSCRIPTION_IDENTIFIER,
    ]
    .concat();
    assert_eq!(properties_of(&v5_subscribe(&mixed, &[FILTER]))?, 256);

    // The limit is one for each block: a CONNECT with 256 properties of its
    // own and 256 Will Properties.
    let both = v5_connect(&user_properties, Some(&user_properties));
    let (PacketV5::Connect(connect), used) = decode_v5(&both)? else {
        return Err("not a CONNECT".into());
    };
    assert_eq!(used, both.len());
    assert_eq!(connect.properties.len(), 256);
    assert_eq!(connect.will.map(|will| will.properties.len()), Some(256));
    Ok(())
}

#[test]
fn a_connect_with_257_properties_is_refused() {
    let frame = v5_connect(&USER_PROPERTY.repeat(PROPERTIES + 1), None);
    assert!(decode_v5(&frame).is_err());
}

#[test]
fn will_properties_of_257_properties_are_refused() {
    let frame = v5_connect(&[], Some(&USER_PROPERTY.repeat(PROPERTIES + 1)));
    assert!(decode_v5(&frame).is_err());
}

#[test]
fn a_publish_with_257_properties_is_refused() {
    let frame = v5_publish(&USER_PROPERTY.repeat(PROPERTIES + 1));
    assert!(decode_v5(&frame).is_err());
    let frame = v5_publish(&SUBSCRIPTION_IDENTIFIER.repeat(PROPERTIES + 1));
    assert!(decode_v5(&frame).is_err());
}

#[test]
fn a_subscribe_with_257_properties_is_refused() {
    let frame = v5_subscribe(&USER_PROPERTY.repeat(PROPERTIES + 1), &[FILTER]);
    assert!(decode_v5(&frame).is_err());
}

// ---- topic filters ------------------------------------------------------------------

#[test]
fn packets_of_1024_topic_filters_are_decoded() -> TestResult {
    let filters = vec![FILTER; FILTERS];
    let (PacketV5::Subscribe(subscribe), _) = decode_v5(&v5_subscribe(&[], &filters))? else {
        return Err("not a 5.0 SUBSCRIBE".into());
    };
    assert_eq!(subscribe.subscriptions.len(), 1024);
    let (PacketV5::Unsubscribe(unsubscribe), _) = decode_v5(&v5_unsubscribe(&filters))? else {
        return Err("not a 5.0 UNSUBSCRIBE".into());
    };
    assert_eq!(unsubscribe.topic_filters.len(), 1024);

    let (Packet::Subscribe(subscribe), _) = decode_packet(&v311_subscribe(&filters))? else {
        return Err("not a 3.1.1 SUBSCRIBE".into());
    };
    assert_eq!(subscribe.subscriptions.len(), 1024);
    let (Packet::Unsubscribe(unsubscribe), _) = decode_packet(&v311_unsubscribe(&filters))? else {
        return Err("not a 3.1.1 UNSUBSCRIBE".into());
    };
    assert_eq!(unsubscribe.topic_filters.len(), 1024);

    // The same two frames as a server takes them from a 3.1.1 client.
    let PacketV5::Subscribe(subscribe) = client_packet(&v311_subscribe(&filters))? else {
        return Err("not a SUBSCRIBE".into());
    };
    assert_eq!(subscribe.subscriptions.len(), 1024);
    let PacketV5::Unsubscribe(unsubscribe) = client_packet(&v311_unsubscribe(&filters))? else {
        return Err("not an UNSUBSCRIBE".into());
    };
    assert_eq!(unsubscribe.topic_filters.len(), 1024);
    Ok(())
}

#[test]
fn a_v5_subscribe_of_1025_topic_filters_is_refused() {
    let frame = v5_subscribe(&[], &vec![FILTER; FILTERS + 1]);
    assert!(decode_v5(&frame).is_err());
}

#[test]
fn a_v5_unsubscribe_of_1025_topic_filters_is_refused() {
    let frame = v5_unsubscribe(&vec![FILTER; FILTERS + 1]);
    assert!(decode_v5(&frame).is_err());
}

#[test]
fn a_v311_subscribe_of_1025_topic_filters_is_refused() {
    let frame = v311_subscribe(&vec![FILTER; FILTERS + 1]);
    assert!(decode_packet(&frame).is_err());
    assert!(client_packet(&frame).is_err());
}

#[test]
fn a_v311_unsubscribe_of_1025_topic_filters_is_refused() {
    let frame = v311_unsubscribe(&vec![FILTER; FILTERS + 1]);
    assert!(decode_packet(&frame).is_err());
    assert!(client_packet(&frame).is_err());
}

// ---- where the decoders stop --------------------------------------------------------

#[test]
fn the_decoders_stop_at_the_limit() {
    // One item more than the limit, and behind it an item that is refused
    // for its own sake. A decoder that stops at the limit does not get to
    // the second one and so does not report it.
    let properties = [
        &USER_PROPERTY.repeat(PROPERTIES + 1)[..],
        ILL_FORMED_PROPERTY,
    ]
    .concat();
    for frame in [
        v5_connect(&properties, None),
        v5_connect(&[], Some(&properties)),
        v5_publish(&properties),
        v5_subscribe(&properties, &[FILTER]),
    ] {
        let refused = decode_v5(&frame).map(|_| ());
        assert!(refused.is_err());
        assert_ne!(refused, Err(Error::BadUtf8));
    }

    let mut filters = vec![FILTER; FILTERS + 1];
    filters.push(ILL_FORMED_FILTER);
    for frame in [v5_subscribe(&[], &filters), v5_unsubscribe(&filters)] {
        let refused = decode_v5(&frame).map(|_| ());
        assert!(refused.is_err());
        assert_ne!(refused, Err(Error::BadUtf8));
    }
    for frame in [v311_subscribe(&filters), v311_unsubscribe(&filters)] {
        let refused = decode_packet(&frame).map(|_| ());
        assert!(refused.is_err());
        assert_ne!(refused, Err(CodecError::BadUtf8));
        let refused = client_packet(&frame).map(|_| ());
        assert!(refused.is_err());
        assert_ne!(refused, Err(Violation::Codec(CodecError::BadUtf8)));
    }
}

// ---- the limit that was exceeded ----------------------------------------------------

#[test]
fn the_refusal_carries_the_limit_and_is_not_a_malformed_packet() {
    let properties = [
        &USER_PROPERTY.repeat(PROPERTIES + 1)[..],
        ILL_FORMED_PROPERTY,
    ]
    .concat();
    for frame in [
        v5_connect(&properties, None),
        v5_connect(&[], Some(&properties)),
        v5_publish(&properties),
        v5_publish(&SUBSCRIPTION_IDENTIFIER.repeat(PROPERTIES + 1)),
        v5_subscribe(&properties, &[FILTER]),
    ] {
        assert_eq!(
            decode_v5(&frame).map(|_| ()),
            Err(Error::TooManyProperties { max: 256 })
        );
    }
    let mut filters = vec![FILTER; FILTERS + 1];
    filters.push(ILL_FORMED_FILTER);
    for frame in [v5_subscribe(&[], &filters), v5_unsubscribe(&filters)] {
        assert_eq!(
            decode_v5(&frame).map(|_| ()),
            Err(Error::TooManyTopicFilters { max: 1024 })
        );
    }
    for frame in [v311_subscribe(&filters), v311_unsubscribe(&filters)] {
        assert_eq!(
            decode_packet(&frame).map(|_| ()),
            Err(CodecError::TooManyTopicFilters { max: 1024 })
        );
        assert_eq!(
            client_packet(&frame).map(|_| ()),
            Err(Violation::Codec(CodecError::TooManyTopicFilters {
                max: 1024
            }))
        );
    }

    // What tells a packet above a limit (Reason Code 0x97) from a malformed
    // one (0x81).
    assert!(Error::TooManyProperties { max: 256 }.exceeds_a_limit());
    assert!(Error::TooManyTopicFilters { max: 1024 }.exceeds_a_limit());
    assert!(!Error::BadUtf8.exceeds_a_limit());
    assert!(!Error::Malformed("anything").exceeds_a_limit());
    assert!(!Error::DuplicateProperty(0x0b).exceeds_a_limit());
    assert_eq!(
        Error::TooManyProperties { max: 256 }.to_string(),
        "more than 256 properties in one property block"
    );
    assert_eq!(
        Error::TooManyTopicFilters { max: 1024 }.to_string(),
        "more than 1024 topic filters in one SUBSCRIBE or UNSUBSCRIBE"
    );
    assert_eq!(
        CodecError::TooManyTopicFilters { max: 1024 }.to_string(),
        "more than 1024 topic filters in one SUBSCRIBE or UNSUBSCRIBE"
    );
    assert_eq!(
        Error::from(CodecError::TooManyTopicFilters { max: 7 }),
        Error::TooManyTopicFilters { max: 7 }
    );
}

#[test]
fn the_limits_are_256_properties_and_1024_topic_filters_unless_given() {
    assert_eq!(DEFAULT_MAX_PROPERTIES, PROPERTIES);
    assert_eq!(DEFAULT_MAX_TOPIC_FILTERS, FILTERS);
    let limits = DecodeLimits::default();
    assert_eq!(limits, DecodeLimits::DEFAULT);
    assert_eq!(
        (limits.max_properties, limits.max_topic_filters),
        (256, 1024)
    );
}

#[test]
fn the_decoders_take_what_the_limits_they_are_given_allow() -> TestResult {
    let narrow = DecodeLimits {
        max_properties: 3,
        max_topic_filters: 2,
    };
    for (properties, expected) in [(3, Ok(())), (4, Err(Error::TooManyProperties { max: 3 }))] {
        let properties = USER_PROPERTY.repeat(properties);
        for frame in [
            v5_connect(&properties, None),
            v5_connect(&[], Some(&properties)),
            v5_publish(&properties),
            v5_subscribe(&properties, &[FILTER]),
        ] {
            assert_eq!(decode_v5_within(&frame, narrow).map(|_| ()), expected);
        }
    }
    for (filters, refused) in [(2, false), (3, true)] {
        let filters = vec![FILTER; filters];
        for frame in [v5_subscribe(&[], &filters), v5_unsubscribe(&filters)] {
            let expected = if refused {
                Err(Error::TooManyTopicFilters { max: 2 })
            } else {
                Ok(())
            };
            assert_eq!(decode_v5_within(&frame, narrow).map(|_| ()), expected);
        }
        for frame in [v311_subscribe(&filters), v311_unsubscribe(&filters)] {
            let expected = if refused {
                Err(CodecError::TooManyTopicFilters { max: 2 })
            } else {
                Ok(())
            };
            assert_eq!(decode_packet_within(&frame, narrow).map(|_| ()), expected);
            assert_eq!(
                client_packet_within(&frame, narrow).map(|_| ()),
                expected.map_err(Violation::Codec)
            );
        }
    }

    // Limits above the default ones: what the default refuses is decoded.
    let wide = DecodeLimits {
        max_properties: 300,
        max_topic_filters: 2000,
    };
    let properties = USER_PROPERTY.repeat(PROPERTIES + 1);
    let filters = vec![FILTER; FILTERS + 1];
    decode_v5_within(&v5_connect(&properties, Some(&properties)), wide)?;
    decode_v5_within(&v5_subscribe(&properties, &filters), wide)?;
    decode_v5_within(&v5_unsubscribe(&filters), wide)?;
    decode_packet_within(&v311_subscribe(&filters), wide)?;
    decode_packet_within(&v311_unsubscribe(&filters), wide)?;
    client_packet_within(&v311_subscribe(&filters), wide)?;
    client_packet_within(&v311_unsubscribe(&filters), wide)?;
    Ok(())
}

#[test]
fn the_property_decoders_count_the_properties_of_one_block() -> TestResult {
    let at_the_limit = block(&USER_PROPERTY.repeat(PROPERTIES));
    let above = block(&USER_PROPERTY.repeat(PROPERTIES + 1));
    // Without a place and with one, the default limit.
    assert_eq!(decode_properties(&mut &at_the_limit[..])?.len(), 256);
    assert_eq!(
        decode_properties(&mut &above[..]),
        Err(Error::TooManyProperties { max: 256 })
    );
    let publish = PropertyBlock::Publish;
    assert_eq!(
        decode_properties_of(publish, &mut &at_the_limit[..])?.len(),
        256
    );
    assert_eq!(
        decode_properties_of(publish, &mut &above[..]),
        Err(Error::TooManyProperties { max: 256 })
    );
    // A limit of one's own; with 0 only the empty block is left.
    assert_eq!(
        decode_properties_within(publish, &mut &above[..], 257)?.len(),
        257
    );
    assert_eq!(
        decode_properties_within(publish, &mut &above[..], 5),
        Err(Error::TooManyProperties { max: 5 })
    );
    assert_eq!(decode_properties_within(publish, &mut &[0x00][..], 0)?, []);
    assert_eq!(
        decode_properties_within(publish, &mut &block(USER_PROPERTY)[..], 0),
        Err(Error::TooManyProperties { max: 0 })
    );
    // The property of another packet within the limit is still that.
    let misplaced = block(&[0x11, 0x00, 0x00, 0x00, 0x0a]);
    assert!(matches!(
        decode_properties_within(publish, &mut &misplaced[..], 5),
        Err(Error::Malformed(_))
    ));
    Ok(())
}
