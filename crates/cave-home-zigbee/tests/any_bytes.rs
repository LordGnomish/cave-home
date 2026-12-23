// SPDX-License-Identifier: Apache-2.0
//! Whatever arrives, on the line or from the air: it is read or refused, and
//! nothing ends because of it.

use cave_home_zigbee::attribute_reporting::ReportAttributes;
use cave_home_zigbee::ezsp::ash::{AshFramer, Frame};
use cave_home_zigbee::ezsp::link::Link;
use cave_home_zigbee::zcl::data_type::{AttributeValue, ZclDataType};
use cave_home_zigbee::zcl::foundation::{
    ConfigureReporting, ReadAttributesResponse, WriteAttributes,
};
use cave_home_zigbee::zcl::frame::ZclFrame;
use std::time::Instant;

/// Bytes that look random and are the same in every run (xorshift, 64 bits).
struct Bytes(u64);

impl Bytes {
    const fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn some(&mut self) -> Vec<u8> {
        let count = self.next() % 90;
        (0..count).map(|_| self.next().to_le_bytes()[3]).collect()
    }
}

#[test]
fn any_message_is_read_or_refused() {
    let mut bytes = Bytes(0x2026_1223);
    let mut read = 0;
    for _ in 0..200_000 {
        let message = bytes.some();
        read += u32::from(ZclFrame::decode(&message).is_ok());
        read += u32::from(ReportAttributes::decode(&message).is_ok());
        read += u32::from(ReadAttributesResponse::decode(&message).is_ok());
        read += u32::from(WriteAttributes::decode(&message).is_ok());
        read += u32::from(ConfigureReporting::decode(&message).is_ok());
    }
    assert!(read > 0);
}

/// What takes several bytes has them all, and one that is cut short is none.
#[test]
fn any_value_of_any_type_takes_what_it_says() {
    let mut bytes = Bytes(0x2026_1224);
    let types: Vec<ZclDataType> = (0..=u8::MAX)
        .filter_map(|id| ZclDataType::from_byte(id).ok())
        .collect();
    // Those of Table 2-11.
    assert_eq!(types.len(), 56);
    for _ in 0..20_000 {
        let message = bytes.some();
        for data_type in &types {
            let Ok((value, used)) = AttributeValue::decode(*data_type, &message) else {
                continue;
            };
            assert!(used <= message.len());
            let is_text = matches!(value, AttributeValue::CharString(_));
            if !is_text {
                assert_eq!(value.encode_value(), message[..used]);
            }
            if used > 0 {
                assert!(AttributeValue::decode(*data_type, &message[..used - 1]).is_err());
            }
            let _ = (value.as_u64(), value.as_i64());
        }
    }
}

#[test]
fn any_noise_on_the_line_is_survived() {
    let mut bytes = Bytes(0x2026_1225);
    let now = Instant::now();
    let mut link = Link::new();
    link.start(now);
    link.receive(
        &Frame::ResetAck {
            version: 2,
            code: 0x0b,
        }
        .to_bytes(),
        now,
    );
    let mut framer = AshFramer::new();
    for _ in 0..100_000 {
        let noise = bytes.some();
        framer.push(&noise);
        while framer.next_frame().is_some() {}
        link.receive(&noise, now);
        while link.next_event().is_some() {}
        link.take_output();
    }
    // And afterwards a good frame is a good frame.
    framer.push(&[0x7e]);
    while framer.next_frame().is_some() {}
    framer.push(&[0x81, 0x60, 0x59, 0x7e]);
    assert!(framer.next_frame().is_some_and(|frame| frame.is_ok()));
}
