// SPDX-License-Identifier: Apache-2.0
//! The examples that the public documents print, byte for byte.
//!
//! - "UART-EZSP Gateway Protocol Reference" (UG101), Silicon Labs, version
//!   9.0.0: "Frame Formats" and "Data Randomization".
//! - "EZSP Reference Guide" (UG100, UG600), Silicon Labs, version 8.2.0:
//!   "Numeric List of Frames" and "Structure Definitions".
//! - "Base Device Behavior Specification" 3.0.1 (16-02828-012), CSA: 10.1.
//! - "Zigbee Cluster Library Specification" revision 8 (07-5123-08), CSA: 2.5.7.

use cave_home_zigbee::ezsp::ash::{AshFramer, Frame, crc_ccitt, randomise};
use cave_home_zigbee::ezsp::commands::{EzspNetworkParameters, frame_id};
use cave_home_zigbee::pairing::InstallCode;
use cave_home_zigbee::zcl::data_type::{AttributeValue, ZclDataType};
use cave_home_zigbee::zcl::foundation::{ConfigureReporting, ReportingDirection};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The examples of "Frame Formats", with what they say. Two are
/// not among them: see [`two_examples_do_not_fit_their_crc`].
fn frames() -> Vec<(Frame, Vec<u8>)> {
    vec![
        // A host sends a cancel byte in front of it ("Reserved Bytes").
        (Frame::Reset, vec![0x1a, 0xc0, 0x38, 0xbc, 0x7e]),
        (
            Frame::ResetAck {
                version: 2,
                code: 2,
            },
            vec![0xc1, 0x02, 0x02, 0x9b, 0x7b, 0x7e],
        ),
        (
            Frame::Data {
                number: 2,
                ack: 5,
                again: false,
                data: vec![0x00, 0x00, 0x00, 0x02],
            },
            vec![0x25, 0x42, 0x21, 0xa8, 0x56, 0xa6, 0x09, 0x7e],
        ),
        (
            Frame::Ack {
                ack: 1,
                ready: true,
            },
            vec![0x81, 0x60, 0x59, 0x7e],
        ),
        (
            Frame::Ack {
                ack: 6,
                ready: false,
            },
            vec![0x8e, 0x91, 0xb6, 0x7e],
        ),
        (
            Frame::Nak {
                ack: 6,
                ready: true,
            },
            vec![0xa6, 0x34, 0xdc, 0x7e],
        ),
        (
            Frame::Nak {
                ack: 5,
                ready: false,
            },
            vec![0xad, 0x85, 0xb7, 0x7e],
        ),
    ]
}

#[test]
fn frames_are_written_as_in_the_document() {
    for (frame, bytes) in frames() {
        assert_eq!(frame.to_bytes(), bytes, "{frame:?}");
    }
}

#[test]
fn frames_are_read_as_in_the_document() -> TestResult {
    for (frame, bytes) in frames() {
        let mut framer = AshFramer::new();
        let read = framer.feed(&bytes)?;
        assert_eq!(read.len(), 1, "{frame:?}");
        assert_eq!(Frame::from_ash(&read[0])?, frame);
    }
    Ok(())
}

/// Two examples of the document have a CRC that is not the one it describes:
/// `C2 01 52 FA BD 7E` (CD 8D would be right, and the text says that the
/// version is 2), and the answer to `version` with the random sequence, which
/// ends in `96 23` (03 2A would be right). The nine others all fit, the same
/// answer without the random sequence among them. So these are misprints.
#[test]
fn two_examples_do_not_fit_their_crc() -> TestResult {
    let printed = [0xc2, 0x01, 0x52, 0xfa, 0xbd, 0x7e];
    assert!(AshFramer::new().feed(&printed).is_err());
    let error = Frame::Error {
        version: 2,
        code: 0x51,
    };
    let read = AshFramer::new().feed(&error.to_bytes())?;
    assert_eq!(read[0].control, 0xc2);
    assert_eq!(read[0].payload, [2, 0x51]);
    assert_eq!(Frame::from_ash(&read[0])?, error);

    let printed = [
        0x53, 0x42, 0xa1, 0xa8, 0x56, 0x28, 0x04, 0x82, 0x96, 0x23, 0x7e,
    ];
    assert!(AshFramer::new().feed(&printed).is_err());
    let answer = Frame::Data {
        number: 5,
        ack: 3,
        again: false,
        data: vec![0x00, 0x80, 0x00, 0x02, 0x02, 0x11, 0x30],
    };
    // Everything but the CRC is as it is printed.
    assert_eq!(answer.to_bytes()[..8], printed[..8]);
    // The two that are printed without the random sequence.
    assert_eq!(crc_ccitt(&[0x53, 0, 0x80, 0, 2, 2, 0x11, 0x30]), 0x6316);
    assert_eq!(crc_ccitt(&[0x25, 0, 0, 0, 2]), 0x1aad);
    Ok(())
}

#[test]
fn the_random_sequence_starts_as_in_the_document() {
    let mut bytes = [0u8; 5];
    randomise(&mut bytes);
    assert_eq!(bytes, [0x42, 0x21, 0xa8, 0x54, 0x2a]);
}

#[test]
fn what_stands_before_a_cancel_byte_is_ignored() -> TestResult {
    let mut framer = AshFramer::new();
    let read = framer.feed(&[
        0x55, 0x99, 0x1a, 0xc1, 0x02, 0x02, 0x9b, 0x7b, 0x7e, 0x81, 0x60, 0x59, 0x7e,
    ])?;
    assert_eq!(read.len(), 2);
    Ok(())
}

#[test]
fn a_substitute_byte_spoils_everything_up_to_the_next_flag() -> TestResult {
    let mut framer = AshFramer::new();
    // The bytes around it are a valid frame.
    assert!(framer.feed(&[0x18, 0x81, 0x60, 0x59, 0x7e]).is_err());
    assert!(framer.feed(&[0x81, 0x60, 0x18, 0x59, 0x7e]).is_err());
    assert_eq!(framer.feed(&[0x81, 0x60, 0x59, 0x7e])?.len(), 1);
    Ok(())
}

#[test]
fn flow_control_bytes_are_no_part_of_a_frame() -> TestResult {
    let mut framer = AshFramer::new();
    let read = framer.feed(&[0x11, 0x81, 0x13, 0x60, 0x59, 0x7e])?;
    assert_eq!(read.len(), 1);
    Ok(())
}

#[test]
fn a_line_that_never_ends_a_frame_does_not_fill_the_memory() -> TestResult {
    let mut framer = AshFramer::new();
    for _ in 0..10_000 {
        framer.feed(&[0x55; 64])?;
    }
    assert!(framer.buffered() <= 512);
    assert!(framer.feed(&[0x7e]).is_err());
    assert_eq!(framer.feed(&[0x81, 0x60, 0x59, 0x7e])?.len(), 1);
    Ok(())
}

#[test]
fn a_frame_of_the_wrong_length_is_none() -> TestResult {
    // A data frame carries 3 to 128 bytes ("Frame Lengths").
    let short = Frame::Data {
        number: 0,
        ack: 0,
        again: false,
        data: vec![1, 2],
    };
    let read = AshFramer::new().feed(&short.to_bytes())?;
    assert!(Frame::from_ash(&read[0]).is_err());
    Ok(())
}

#[test]
fn frame_ids_are_those_of_the_numeric_list() {
    assert_eq!(frame_id::VERSION, 0x0000);
    assert_eq!(frame_id::NETWORK_INIT, 0x0017);
    assert_eq!(frame_id::FORM_NETWORK, 0x001e);
    assert_eq!(frame_id::LEAVE_NETWORK, 0x0020);
    assert_eq!(frame_id::PERMIT_JOINING, 0x0022);
    assert_eq!(frame_id::GET_NETWORK_PARAMETERS, 0x0028);
}

/// `sl_zigbee_network_parameters_t`: the update id comes before the channels.
#[test]
fn network_parameters_are_in_the_order_of_the_structure() -> TestResult {
    let answer = [
        0x00, 0x01, 0xef, 0xcd, 0xab, 0x89, 0x67, 0x45, 0x23, 0x01, 0x2b, 0x1a, 0x08, 0x0f, 0x00,
        0x00, 0x00, 0x07, 0x00, 0xf8, 0xff, 0x07,
    ];
    let parameters = EzspNetworkParameters::decode(&answer)?;
    assert_eq!(parameters.network_update_id, 7);
    assert_eq!(parameters.pan_id, 0x1a2b);
    assert_eq!(parameters.channel, 15);
    Ok(())
}

/// 10.1.1 prints this install code and its check value, 10.1.2 the key.
#[test]
fn an_install_code_gives_the_key_in_the_document() -> TestResult {
    let code = InstallCode::from_hex("83FE D340 7A93 9723 A5C6 39B2 6916 D505 C3B5")?;
    assert_eq!(code.crc(), 0xb5c3);
    assert!(code.crc_valid());
    assert_eq!(
        code.link_key(),
        [
            0x66, 0xb6, 0x90, 0x09, 0x81, 0xe1, 0xee, 0x3c, 0xa4, 0x20, 0x6b, 0x6b, 0x86, 0x1c,
            0x02, 0xbb
        ]
    );
    let typo = InstallCode::from_hex("83FE D340 7A93 9723 A5C6 39B2 6916 D506 C3B5")?;
    assert!(!typo.crc_valid());
    Ok(())
}

/// 2.5.7.1.7: an analog type has a reportable change, a discrete one has none.
#[test]
fn a_reporting_record_has_the_change_that_counts() -> TestResult {
    let temperature = ConfigureReporting {
        direction: ReportingDirection::Reported,
        attribute_id: 0x0000,
        data_type: ZclDataType::Int16,
        min_interval: 10,
        max_interval: 3600,
        reportable_change: Some(AttributeValue::Int16(20)),
    };
    let bytes = [0x00, 0x00, 0x00, 0x29, 0x0a, 0x00, 0x10, 0x0e, 0x14, 0x00];
    assert_eq!(temperature.encode(), bytes);
    assert_eq!(ConfigureReporting::decode(&bytes)?, (temperature, 10));

    let on_off = ConfigureReporting {
        direction: ReportingDirection::Reported,
        attribute_id: 0x0000,
        data_type: ZclDataType::Boolean,
        min_interval: 0,
        max_interval: 600,
        reportable_change: None,
    };
    let bytes = [0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x58, 0x02];
    assert_eq!(on_off.encode(), bytes);
    assert_eq!(ConfigureReporting::decode(&bytes)?, (on_off, 8));
    Ok(())
}

/// Table 2-11: a report with a type this crate has no use for does not hide
/// the attributes behind it.
#[test]
fn every_type_of_the_table_has_a_length() -> TestResult {
    use cave_home_zigbee::attribute_reporting::ReportAttributes;
    let report = [
        0x01, 0x00, 0x18, 0x05, // 8-bit bitmap
        0x02, 0x00, 0x19, 0x21, 0x00, // 16-bit bitmap
        0x03, 0x00, 0x22, 0x01, 0x02, 0x03, // 24-bit unsigned
        0x04, 0x00, 0x25, 1, 2, 3, 4, 5, 6, // 48-bit unsigned
        0x05, 0x00, 0x39, 0x00, 0x00, 0x80, 0x3f, // single precision
        0x06, 0x00, 0x41, 0x02, 0xaa, 0xbb, // octet string
        0x07, 0x00, 0x4c, 0x02, 0x00, 0x20, 0x07, 0x10, 0x01, // structure
        0x08, 0x00, 0x48, 0x20, 0x02, 0x00, 0x01, 0x02, // array
        0x09, 0x00, 0xf0, 1, 2, 3, 4, 5, 6, 7, 8, // IEEE address
        0x0a, 0x00, 0x42, 0xff, // a string that is not there
        0x0b, 0x00, 0x31, 0x15, 0x00, // 16-bit enumeration
    ];
    let read = ReportAttributes::decode(&report)?;
    assert_eq!(read.records.len(), 11);
    assert_eq!(read.records[0].1.as_u64(), Some(5));
    assert_eq!(read.records[1].1.as_u64(), Some(0x21));
    assert_eq!(read.records[2].1.as_u64(), Some(0x0003_0201));
    assert_eq!(read.records[10].1.as_u64(), Some(0x15));
    assert_eq!(read.encode(), report);
    Ok(())
}
