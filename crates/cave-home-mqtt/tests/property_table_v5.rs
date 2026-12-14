//! Which MQTT 5.0 property the packet decoder takes in which packet.
//!
//! "5.0" is the OASIS Standard "MQTT Version 5.0" (7 March 2019). §2.2.2.2:
//! "A Control Packet which contains an Identifier which is not valid for its
//! packet type, or contains a value not of the specified data type, is a
//! Malformed Packet." Table 2-4 of that section lists the 27 identifiers,
//! each with its data type and with the packets — and the Will Properties of
//! a CONNECT — it belongs to.
//!
//! [`TABLE_2_4`] is that table, typed in row by row from the standard. The
//! tests put one property at a time into every packet that has a property
//! block, written out in bytes from the packet layouts of §3, and compare
//! what `decode_v5` does with the row of the table.

use cave_home_mqtt::v5::{
    Error, Property, PropertyBlock, decode_properties, decode_properties_of, decode_v5,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The fourteen places a property can stand in: the thirteen control packets
/// with a property block (§2.2.2) and the Will Properties of a CONNECT
/// (§3.1.3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Connect,
    Will,
    ConnAck,
    Publish,
    PubAck,
    PubRec,
    PubRel,
    PubComp,
    Subscribe,
    SubAck,
    Unsubscribe,
    UnsubAck,
    Disconnect,
    Auth,
}

use Block::{
    Auth, ConnAck, Connect, Disconnect, PubAck, PubComp, PubRec, PubRel, Publish, SubAck,
    Subscribe, UnsubAck, Unsubscribe, Will,
};

const BLOCKS: [Block; 14] = [
    Connect,
    Will,
    ConnAck,
    Publish,
    PubAck,
    PubRec,
    PubRel,
    PubComp,
    Subscribe,
    SubAck,
    Unsubscribe,
    UnsubAck,
    Disconnect,
    Auth,
];

/// The column "Type" of Table 2-4 (§1.5 for the encodings).
#[derive(Clone, Copy, Debug)]
enum Type {
    Byte,
    TwoByteInteger,
    FourByteInteger,
    VariableByteInteger,
    Utf8String,
    BinaryData,
    Utf8StringPair,
}

/// One row of Table 2-4: the identifier, the type of the value, and the
/// column "Packet / Will Properties".
type Row = (u8, Type, &'static [Block]);

/// Table 2-4 - Properties.
const TABLE_2_4: [Row; 27] = [
    // Payload Format Indicator
    (0x01, Type::Byte, &[Publish, Will]),
    // Message Expiry Interval
    (0x02, Type::FourByteInteger, &[Publish, Will]),
    // Content Type
    (0x03, Type::Utf8String, &[Publish, Will]),
    // Response Topic
    (0x08, Type::Utf8String, &[Publish, Will]),
    // Correlation Data
    (0x09, Type::BinaryData, &[Publish, Will]),
    // Subscription Identifier
    (0x0b, Type::VariableByteInteger, &[Publish, Subscribe]),
    // Session Expiry Interval
    (0x11, Type::FourByteInteger, &[Connect, ConnAck, Disconnect]),
    // Assigned Client Identifier
    (0x12, Type::Utf8String, &[ConnAck]),
    // Server Keep Alive
    (0x13, Type::TwoByteInteger, &[ConnAck]),
    // Authentication Method
    (0x15, Type::Utf8String, &[Connect, ConnAck, Auth]),
    // Authentication Data
    (0x16, Type::BinaryData, &[Connect, ConnAck, Auth]),
    // Request Problem Information
    (0x17, Type::Byte, &[Connect]),
    // Will Delay Interval
    (0x18, Type::FourByteInteger, &[Will]),
    // Request Response Information
    (0x19, Type::Byte, &[Connect]),
    // Response Information
    (0x1a, Type::Utf8String, &[ConnAck]),
    // Server Reference
    (0x1c, Type::Utf8String, &[ConnAck, Disconnect]),
    // Reason String
    (
        0x1f,
        Type::Utf8String,
        &[
            ConnAck, PubAck, PubRec, PubRel, PubComp, SubAck, UnsubAck, Disconnect, Auth,
        ],
    ),
    // Receive Maximum
    (0x21, Type::TwoByteInteger, &[Connect, ConnAck]),
    // Topic Alias Maximum
    (0x22, Type::TwoByteInteger, &[Connect, ConnAck]),
    // Topic Alias
    (0x23, Type::TwoByteInteger, &[Publish]),
    // Maximum QoS
    (0x24, Type::Byte, &[ConnAck]),
    // Retain Available
    (0x25, Type::Byte, &[ConnAck]),
    // User Property
    (
        0x26,
        Type::Utf8StringPair,
        &[
            Connect,
            ConnAck,
            Publish,
            Will,
            PubAck,
            PubRec,
            PubRel,
            PubComp,
            Subscribe,
            SubAck,
            Unsubscribe,
            UnsubAck,
            Disconnect,
            Auth,
        ],
    ),
    // Maximum Packet Size
    (0x27, Type::FourByteInteger, &[Connect, ConnAck]),
    // Wildcard Subscription Available
    (0x28, Type::Byte, &[ConnAck]),
    // Subscription Identifier Available
    (0x29, Type::Byte, &[ConnAck]),
    // Shared Subscription Available
    (0x2a, Type::Byte, &[ConnAck]),
];

/// One property on the wire: the identifier and a value of its type. Every
/// value is one the sections on the single properties allow: 1 for a Byte,
/// 10 for an integer, one character for a string.
fn property(identifier: u8, value: Type) -> Vec<u8> {
    let value: &[u8] = match value {
        Type::Byte | Type::VariableByteInteger => &[0x01],
        Type::TwoByteInteger => &[0x00, 0x0a],
        Type::FourByteInteger => &[0x00, 0x00, 0x00, 0x0a],
        Type::Utf8String | Type::BinaryData => &[0x00, 0x01, b'x'],
        Type::Utf8StringPair => &[0x00, 0x01, b'k', 0x00, 0x01, b'v'],
    };
    [&[identifier][..], value].concat()
}

/// A property block (§2.2.2.1): the Property Length, then the properties.
/// The blocks of these tests are shorter than 128 bytes, so the length is
/// one byte.
fn block_of(properties: &[u8]) -> Result<Vec<u8>, std::num::TryFromIntError> {
    let mut out = vec![u8::try_from(properties.len())?];
    out.extend_from_slice(properties);
    Ok(out)
}

/// A whole control packet with `properties` as the property block of `block`
/// and nothing else that could be refused: the fixed header (§2.1) with a
/// one-byte Remaining Length, the variable header and the payload of §3.
fn frame(block: Block, properties: &[u8]) -> Result<Vec<u8>, std::num::TryFromIntError> {
    let properties = block_of(properties)?;
    // Protocol Name "MQTT", Protocol Version 5, Connect Flags, Keep Alive 0
    // (§3.1.2); the flags are Clean Start, with the Will Flag for the Will
    // Properties.
    let connect = |flags: u8| [0x00, 0x04, b'M', b'Q', b'T', b'T', 0x05, flags, 0x00, 0x00];
    let client_id: &[u8] = &[0x00, 0x01, b'c'];
    let topic: &[u8] = &[0x00, 0x01, b't'];
    let packet_id: &[u8] = &[0x00, 0x01];
    let (first, body): (u8, Vec<u8>) = match block {
        // §3.1: variable header, properties, client identifier.
        Connect => (0x10, [&connect(0x02)[..], &properties, client_id].concat()),
        // §3.1.3: client identifier, Will Properties, Will Topic, a Will
        // Payload of no bytes. The CONNECT's own property block is empty.
        Will => (
            0x10,
            [
                &connect(0x06)[..],
                &[0x00],
                client_id,
                &properties,
                topic,
                &[0x00, 0x00],
            ]
            .concat(),
        ),
        // §3.2: Connect Acknowledge Flags, Reason Code 0x00, properties.
        ConnAck => (0x20, [&[0x00, 0x00][..], &properties].concat()),
        // §3.3 at QoS 0: Topic Name, properties, a payload of one byte.
        Publish => (0x30, [topic, &properties, b"p"].concat()),
        // §3.4-§3.7: Packet Identifier, Reason Code 0x00, properties.
        PubAck => (0x40, [packet_id, &[0x00], &properties].concat()),
        PubRec => (0x50, [packet_id, &[0x00], &properties].concat()),
        PubRel => (0x62, [packet_id, &[0x00], &properties].concat()),
        PubComp => (0x70, [packet_id, &[0x00], &properties].concat()),
        // §3.8: Packet Identifier, properties, one Topic Filter with
        // Subscription Options 0.
        Subscribe => (0x82, [packet_id, &properties, topic, &[0x00]].concat()),
        // §3.9, §3.11: Packet Identifier, properties, one Reason Code 0x00.
        SubAck => (0x90, [packet_id, &properties, &[0x00]].concat()),
        UnsubAck => (0xb0, [packet_id, &properties, &[0x00]].concat()),
        // §3.10: Packet Identifier, properties, one Topic Filter.
        Unsubscribe => (0xa2, [packet_id, &properties, topic].concat()),
        // §3.14, §3.15: Reason Code 0x00, properties.
        Disconnect => (0xe0, [&[0x00][..], &properties].concat()),
        Auth => (0xf0, [&[0x00][..], &properties].concat()),
    };
    let mut out = vec![first, u8::try_from(body.len())?];
    out.extend(body);
    Ok(out)
}

/// The packets Table 2-4 names for `identifier`.
fn listed(identifier: u8) -> Result<&'static [Block], String> {
    TABLE_2_4
        .iter()
        .find(|row| row.0 == identifier)
        .map(|row| row.2)
        .ok_or_else(|| format!("0x{identifier:02x} is not in Table 2-4"))
}

/// How many properties the section on each packet's property block
/// describes, the Property Length aside: §3.1.2.11, §3.1.3.2, §3.2.2.3,
/// §3.3.2.3, §3.4.2.2, §3.5.2.2, §3.6.2.2, §3.7.2.2, §3.8.2.1, §3.9.2.1,
/// §3.10.2.1, §3.11.2.1, §3.14.2.2, §3.15.2.2.
const DESCRIBED_IN_SECTION_3: [(Block, usize); 14] = [
    (Connect, 9),
    (Will, 7),
    (ConnAck, 17),
    (Publish, 8),
    (PubAck, 2),
    (PubRec, 2),
    (PubRel, 2),
    (PubComp, 2),
    (Subscribe, 2),
    (SubAck, 2),
    (Unsubscribe, 1),
    (UnsubAck, 2),
    (Disconnect, 4),
    (Auth, 4),
];

#[test]
fn the_table_has_the_27_identifiers_and_64_packet_entries_of_the_standard() {
    assert_eq!(TABLE_2_4.len(), 27);
    // Ascending and without a repeat, as in the standard.
    assert!(TABLE_2_4.windows(2).all(|pair| pair[0].0 < pair[1].0));
    // 27 x 14 cells; the column "Packet / Will Properties" has 64 entries
    // in all, so 314 cells are refusals.
    let entries: usize = TABLE_2_4.iter().map(|row| row.2.len()).sum();
    assert_eq!(entries, 64);
    assert_eq!(TABLE_2_4.len() * BLOCKS.len() - entries, 314);
    // The table read by column agrees with the sections of §3, which
    // describe the properties packet by packet.
    for (block, described) in DESCRIBED_IN_SECTION_3 {
        let rows = TABLE_2_4
            .iter()
            .filter(|row| row.2.contains(&block))
            .count();
        assert_eq!(rows, described, "{block:?}");
    }
}

#[test]
fn every_property_is_accepted_in_the_packets_table_2_4_lists_it_for() -> TestResult {
    for (identifier, value, blocks) in TABLE_2_4 {
        for &block in blocks {
            let frame = frame(block, &property(identifier, value))?;
            match decode_v5(&frame) {
                Ok((_packet, used)) => assert_eq!(used, frame.len()),
                Err(error) => {
                    return Err(format!("0x{identifier:02x} in {block:?}: {error}").into());
                }
            }
        }
    }
    Ok(())
}

/// Every identifier Table 2-4 does not list for `block` makes the packet a
/// Malformed Packet (§2.2.2.2).
fn refuses_the_properties_of_other_packets(block: Block) -> TestResult {
    let mut refused = 0;
    for (identifier, value, blocks) in TABLE_2_4 {
        if blocks.contains(&block) {
            continue;
        }
        let frame = frame(block, &property(identifier, value))?;
        let decoded = decode_v5(&frame);
        assert!(
            matches!(decoded, Err(Error::Malformed(_))),
            "0x{identifier:02x} in {block:?}: {decoded:?}"
        );
        refused += 1;
    }
    assert!(refused > 0, "{block:?}");
    Ok(())
}

#[test]
fn connect_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(Connect)
}

#[test]
fn will_properties_refuse_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(Will)
}

#[test]
fn connack_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(ConnAck)
}

#[test]
fn publish_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(Publish)
}

#[test]
fn puback_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(PubAck)
}

#[test]
fn pubrec_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(PubRec)
}

#[test]
fn pubrel_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(PubRel)
}

#[test]
fn pubcomp_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(PubComp)
}

#[test]
fn subscribe_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(Subscribe)
}

#[test]
fn suback_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(SubAck)
}

#[test]
fn unsubscribe_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(Unsubscribe)
}

#[test]
fn unsuback_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(UnsubAck)
}

#[test]
fn disconnect_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(Disconnect)
}

#[test]
fn auth_refuses_the_properties_of_other_packets() -> TestResult {
    refuses_the_properties_of_other_packets(Auth)
}

#[test]
fn a_property_of_another_packet_is_refused_before_the_rest_of_the_block_is_read() -> TestResult {
    // A Subscription Identifier in a CONNECT, and behind it an identifier
    // that is not assigned at all (0x07): the packet is refused for the
    // first of the two.
    let misplaced_first = frame(Connect, &[0x0b, 0x01, 0x07, 0x00])?;
    let decoded = decode_v5(&misplaced_first);
    assert!(matches!(decoded, Err(Error::Malformed(_))), "{decoded:?}");
    // The other way round it is the unassigned identifier that is reported,
    // as before.
    let unassigned_first = frame(Connect, &[0x07, 0x00, 0x0b, 0x01])?;
    assert_eq!(
        decode_v5(&unassigned_first),
        Err(Error::UnknownProperty(0x07))
    );
    // An unassigned identifier is reported as such in every packet.
    for block in BLOCKS {
        assert_eq!(
            decode_v5(&frame(block, &[0x07, 0x00])?),
            Err(Error::UnknownProperty(0x07)),
            "{block:?}"
        );
    }
    Ok(())
}

// ---- the decoder for one property block ---------------------------------------------

impl Block {
    /// The crate's name for this place of a property block.
    const fn place(self) -> PropertyBlock {
        match self {
            Connect => PropertyBlock::Connect,
            Will => PropertyBlock::Will,
            ConnAck => PropertyBlock::ConnAck,
            Publish => PropertyBlock::Publish,
            PubAck => PropertyBlock::PubAck,
            PubRec => PropertyBlock::PubRec,
            PubRel => PropertyBlock::PubRel,
            PubComp => PropertyBlock::PubComp,
            Subscribe => PropertyBlock::Subscribe,
            SubAck => PropertyBlock::SubAck,
            Unsubscribe => PropertyBlock::Unsubscribe,
            UnsubAck => PropertyBlock::UnsubAck,
            Disconnect => PropertyBlock::Disconnect,
            Auth => PropertyBlock::Auth,
        }
    }
}

#[test]
fn property_block_admits_the_cells_of_table_2_4_and_nothing_else() {
    for block in BLOCKS {
        for identifier in 0..=u8::MAX {
            let listed = TABLE_2_4
                .iter()
                .any(|row| row.0 == identifier && row.2.contains(&block));
            assert_eq!(
                block.place().admits(identifier),
                listed,
                "0x{identifier:02x} in {block:?}"
            );
            // §3.3.2.3.8 and the User Property section of every packet.
            let repeats = identifier == 0x26 || (identifier == 0x0b && block == Publish);
            assert_eq!(
                block.place().repeats(identifier),
                repeats,
                "0x{identifier:02x} in {block:?}"
            );
        }
    }
}

#[test]
fn decode_properties_of_reads_one_block_for_its_place() -> TestResult {
    // Session Expiry Interval 10 and a User Property, then a byte that is
    // not part of the block.
    let bytes = [
        0x0c, 0x11, 0x00, 0x00, 0x00, 0x0a, 0x26, 0x00, 0x01, b'k', 0x00, 0x01, b'v', 0xff,
    ];
    let mut cursor = &bytes[..];
    assert_eq!(
        decode_properties_of(PropertyBlock::Connect, &mut cursor)?,
        [
            Property::SessionExpiryInterval(10),
            Property::UserProperty("k".to_owned(), "v".to_owned()),
        ]
    );
    assert_eq!(cursor, [0xff]);

    // The same block is not one of a PUBLISH: refused at the Session Expiry
    // Interval, with the cursor behind the Property Length as for every
    // other refusal.
    let mut cursor = &bytes[..];
    assert_eq!(
        decode_properties_of(PropertyBlock::Publish, &mut cursor),
        Err(Error::Malformed(
            "PUBLISH with a property of another packet (§2.2.2.2)"
        ))
    );
    assert_eq!(cursor, &bytes[1..]);

    // Without a place every assigned identifier is taken, as before.
    let mut cursor = &bytes[..];
    assert_eq!(decode_properties(&mut cursor)?.len(), 2);
    assert_eq!(cursor, [0xff]);
    Ok(())
}

#[test]
fn the_refusal_names_the_packet() -> TestResult {
    for block in BLOCKS {
        // Will Delay Interval belongs to the Will Properties only, Topic
        // Alias to a PUBLISH only.
        let misplaced = if block == Will { 0x23 } else { 0x18 };
        let value = if block == Will {
            Type::TwoByteInteger
        } else {
            Type::FourByteInteger
        };
        let Err(error) = decode_v5(&frame(block, &property(misplaced, value))?) else {
            return Err(format!("{block:?} accepted 0x{misplaced:02x}").into());
        };
        assert_eq!(
            error.to_string(),
            format!(
                "malformed packet: {} with a property of another packet (§2.2.2.2)",
                block.place().name()
            )
        );
    }
    assert_eq!(Will.place().name(), "Will Properties");
    assert_eq!(UnsubAck.place().name(), "UNSUBACK");
    Ok(())
}

// ---- how often a property may appear ------------------------------------------------

/// The same property twice in the property block of `block`.
fn twice(block: Block, identifier: u8, value: Type) -> Result<Vec<u8>, std::num::TryFromIntError> {
    let one = property(identifier, value);
    frame(block, &[&one[..], &one].concat())
}

#[test]
fn user_property_repeats_in_every_packet_and_subscription_identifier_in_a_publish() -> TestResult {
    // "The User Property is allowed to appear multiple times" is said in the
    // section of every packet (§3.1.2.11.8, §3.1.3.2.8, §3.2.2.3.10, ...).
    // §3.3.2.3.8: "Multiple Subscription Identifiers will be included if the
    // publication is the result of a match to more than one subscription".
    for block in BLOCKS {
        let frame = twice(block, 0x26, Type::Utf8StringPair)?;
        let (_packet, used) = decode_v5(&frame)?;
        assert_eq!(used, frame.len(), "{block:?}");
    }
    let frame = twice(Publish, 0x0b, Type::VariableByteInteger)?;
    let (_packet, used) = decode_v5(&frame)?;
    assert_eq!(used, frame.len());
    Ok(())
}

#[test]
fn no_other_property_appears_twice_in_a_packet() -> TestResult {
    // "It is a Protocol Error to include ... more than once" closes the
    // section of every property but User Property; the Subscription
    // Identifier of a SUBSCRIBE has a test of its own below.
    for (identifier, value, blocks) in TABLE_2_4 {
        if identifier == 0x26 || identifier == 0x0b {
            continue;
        }
        for &block in blocks {
            assert_eq!(
                decode_v5(&twice(block, identifier, value)?),
                Err(Error::DuplicateProperty(identifier)),
                "{block:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_subscribe_has_at_most_one_subscription_identifier() -> TestResult {
    // §3.8.2.1.2: "It is a Protocol Error to include the Subscription
    // Identifier more than once."
    let once = frame(Subscribe, &property(0x0b, Type::VariableByteInteger))?;
    let (_packet, used) = decode_v5(&once)?;
    assert_eq!(used, once.len());
    assert_eq!(
        decode_v5(&twice(Subscribe, 0x0b, Type::VariableByteInteger)?),
        Err(Error::DuplicateProperty(0x0b))
    );
    assert_eq!(listed(0x0b)?, [Publish, Subscribe]);
    Ok(())
}
