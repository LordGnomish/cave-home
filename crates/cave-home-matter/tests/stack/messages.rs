// SPDX-License-Identifier: Apache-2.0
//! What goes over the network (Matter core specification, 4.4 to 4.7).

use crate::{TestResult, hex};
use cave_home_matter::message::{Header, Payload, Window, open_message, seal_message};

fn payload() -> Payload {
    Payload {
        from_initiator: true,
        wants_ack: true,
        ack: None,
        opcode: 0x20,
        exchange: 0x1234,
        protocol: 0,
        body: vec![0x15, 0x18],
    }
}

#[test]
fn the_head_of_a_message_is_laid_out_as_in_the_specification() -> TestResult {
    let header = Header {
        session: 0,
        counter: 0x0102_0304,
        source: Some(0x1122_3344_5566_7788),
        destination: None,
    };
    let mut bytes = header.to_bytes();
    assert_eq!(bytes, hex("04 0000 00 04030201 8877665544332211")?);
    bytes.extend(payload().to_bytes());
    assert_eq!(bytes.get(16..), Some(&hex("05 20 3412 0000 15 18")?[..]));
    let (read, rest) = Header::from_bytes(&bytes)?;
    assert_eq!(read, header);
    assert_eq!(Payload::from_bytes(rest)?, payload());

    let answer = Header {
        source: None,
        destination: Some(0x1122_3344_5566_7788),
        ..header
    };
    assert_eq!(
        answer.to_bytes(),
        hex("01 0000 00 04030201 8877665544332211")?
    );
    let answer = Payload {
        from_initiator: false,
        wants_ack: false,
        ack: Some(0x0102_0304),
        opcode: 0x10,
        body: vec![],
        ..payload()
    };
    assert_eq!(answer.to_bytes(), hex("02 10 3412 0000 04030201")?);
    assert_eq!(Payload::from_bytes(&answer.to_bytes())?, answer);
    Ok(())
}

/// Parts that nobody here needs are passed over: extensions of the message and
/// of the payload, and the number of a maker.
#[test]
fn what_others_may_add_is_passed_over() -> TestResult {
    let bytes = hex("00 0700 20 01000000 0200 aaaa 09 02 0100 0100 0300 bbbbbb 77")?;
    let (header, rest) = Header::from_bytes(&bytes)?;
    assert_eq!((header.session, header.counter), (7, 1));
    let payload = Payload::from_bytes(rest)?;
    assert_eq!((payload.opcode, payload.protocol), (2, 1));
    assert_eq!(payload.body, [0x77]);
    Ok(())
}

#[test]
fn what_is_no_message_is_refused() -> TestResult {
    for bytes in [
        "",
        "00 0000 00 040302",
        // Another version of the protocol.
        "10 0000 00 04030201",
        // A message to a group, one that hides its head, one that says that it
        // has a source and ends before it.
        "02 0000 01 04030201 0100",
        "00 0100 80 04030201",
        "04 0000 00 04030201 88",
        "00 0700 20 01000000 ff00 aa",
    ] {
        assert!(Header::from_bytes(&hex(bytes)?).is_err(), "`{bytes}`");
    }
    for bytes in [
        "",
        "05 20 3412 00",
        "02 10 3412 0000 0403",
        "08 02 0100 0100 0300 bb",
    ] {
        assert!(Payload::from_bytes(&hex(bytes)?).is_err(), "`{bytes}`");
    }
    // The payload of another maker's protocol is nobody's here.
    let foreign = Payload::from_bytes(&hex("10 20 3412 0000 f1ff")?);
    assert!(foreign.is_err());
    Ok(())
}

#[test]
fn a_sealed_message_is_opened_by_whom_it_is_for() -> TestResult {
    let header = Header {
        session: 9,
        counter: 77,
        source: None,
        destination: None,
    };
    let key = [3; 16];
    let sealed = seal_message(&header, &payload(), &key, 5)?;
    let (read, rest) = Header::from_bytes(&sealed)?;
    assert_eq!(read, header);
    let head = sealed.len() - rest.len();
    let opened = |key: &[u8; 16], node| open_message(&sealed, head, &header, key, node);
    assert_eq!(opened(&key, 5)?, payload());
    // Somebody else's key, another sender.
    assert!(opened(&[4; 16], 5).is_err());
    assert!(opened(&key, 6).is_err());
    // The head is sealed as well: it cannot be changed on the way.
    let mut other = sealed.clone();
    if let Some(counter) = other.get_mut(4) {
        *counter ^= 1;
    }
    let (changed, _) = Header::from_bytes(&other)?;
    assert!(open_message(&other, head, &changed, &key, 5).is_err());
    Ok(())
}

/// 4.6.5: a message is taken once, also when the network turns the order
/// around.
#[test]
fn every_message_counts_once() {
    let mut seen = Window::default();
    assert!(seen.takes(100), "the first one says where the count is");
    assert!(!seen.takes(100));
    assert!(seen.takes(102));
    assert!(seen.takes(101), "it was overtaken");
    assert!(!seen.takes(101));
    assert!(!seen.takes(102));
    // As far back as somebody remembers.
    assert!(seen.takes(102 - 32));
    assert!(!seen.takes(102 - 32));
    assert!(!seen.takes(102 - 33));
    assert!(seen.takes(1000));
    assert!(!seen.takes(102));
    assert!(seen.takes(999));
    assert!(seen.takes(1000 - 32));
    assert!(!seen.takes(1000));
    assert!(seen.takes(u32::MAX));
    assert!(!seen.takes(0), "a sealed count does not begin again");
}

/// Before a session there is no key, and a device that has started again counts
/// from anywhere (4.6.5.3).
#[test]
fn without_a_key_a_count_may_begin_again() {
    let mut seen = Window::open();
    assert!(seen.takes(1000));
    assert!(!seen.takes(1000));
    assert!(!seen.takes(990) || !seen.takes(990));
    assert!(seen.takes(3), "it has started again");
    assert!(!seen.takes(3));
}
