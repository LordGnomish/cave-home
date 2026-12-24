// SPDX-License-Identifier: Apache-2.0
//! The frames between the hub and a KNX interface, byte for byte. The layouts
//! are those of the KNXnet/IP core, tunnelling and routing services and of
//! cEMI; the values in them are our own.

use cave_home_knx::cemi::{Cemi, Heard, Message};
use cave_home_knx::knxip::{Description, Endpoint, Family, Frame, KNXIP_PORT, Status, Tunnels};
use cave_home_knx::{GroupAddress, GroupService, GroupTelegram, IndividualAddress, Payload};
use std::net::Ipv4Addr;
use std::time::Duration;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The bytes written in `text`.
fn bytes(text: &str) -> Result<Vec<u8>, std::num::ParseIntError> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16))
        .collect()
}

const fn hub() -> Endpoint {
    Endpoint::udp(Ipv4Addr::new(192, 0, 2, 10), 50_000)
}

/// Each frame is written as these bytes and read back from them.
#[test]
fn frames_are_written_and_read() -> TestResult {
    let hub_block = "08 01 c0 00 02 0a c3 50";
    let cemi = vec![0x11, 0x00];
    let frames = [
        (
            Frame::SearchRequest { answer_to: hub() },
            format!("06 10 02 01 00 0e {hub_block}"),
        ),
        (
            Frame::DescriptionRequest { answer_to: hub() },
            format!("06 10 02 03 00 0e {hub_block}"),
        ),
        (
            Frame::ConnectRequest {
                control: hub(),
                data: hub(),
            },
            format!("06 10 02 05 00 1a {hub_block} {hub_block} 04 04 02 00"),
        ),
        (
            Frame::ConnectionStateRequest {
                channel: 7,
                control: hub(),
            },
            format!("06 10 02 07 00 10 07 00 {hub_block}"),
        ),
        (
            Frame::ConnectionStateResponse {
                channel: 7,
                status: Status::NoSuchConnection,
            },
            "06 10 02 08 00 08 07 21".to_owned(),
        ),
        (
            Frame::DisconnectRequest {
                channel: 7,
                control: hub(),
            },
            format!("06 10 02 09 00 10 07 00 {hub_block}"),
        ),
        (
            Frame::DisconnectResponse {
                channel: 7,
                status: Status::Fine,
            },
            "06 10 02 0a 00 08 07 00".to_owned(),
        ),
        (
            Frame::TunnellingRequest {
                channel: 7,
                sequence: 255,
                cemi: cemi.clone(),
            },
            "06 10 04 20 00 0c 04 07 ff 00 11 00".to_owned(),
        ),
        (
            Frame::TunnellingAck {
                channel: 7,
                sequence: 255,
                status: Status::Fine,
            },
            "06 10 04 21 00 0a 04 07 ff 00".to_owned(),
        ),
        (
            Frame::RoutingIndication { cemi },
            "06 10 05 30 00 08 11 00".to_owned(),
        ),
        (
            Frame::RoutingLostMessage { lost: 5 },
            "06 10 05 31 00 0a 04 00 00 05".to_owned(),
        ),
        (
            Frame::RoutingBusy {
                wait: Duration::from_millis(100),
                control: 0,
            },
            "06 10 05 32 00 0c 06 00 00 64 00 00".to_owned(),
        ),
        (
            Frame::ConnectResponse {
                channel: 7,
                status: Status::Fine,
                data: Some((hub(), IndividualAddress::parse("1.1.250")?)),
            },
            format!("06 10 02 06 00 14 07 00 {hub_block} 04 04 11 fa"),
        ),
        (
            Frame::ConnectResponse {
                channel: 0,
                status: Status::NoMoreConnections,
                data: None,
            },
            "06 10 02 06 00 08 00 24".to_owned(),
        ),
    ];
    for (frame, text) in frames {
        let written = bytes(&text)?;
        assert_eq!(frame.encode()?, written, "{frame:?}");
        assert_eq!(Frame::decode(&written)?, frame, "{text}");
    }
    Ok(())
}

/// Some interfaces answer a refusal with everything a connection would have.
#[test]
fn a_refusal_may_have_more_behind_it() -> TestResult {
    let refusal = bytes("06 10 02 06 00 12 00 24 00 00 00 00 00 00 00 00 00 00")?;
    assert_eq!(
        Frame::decode(&refusal)?,
        Frame::ConnectResponse {
            channel: 0,
            status: Status::NoMoreConnections,
            data: None,
        }
    );
    Ok(())
}

/// Over TCP nobody writes where to answer: it is the connection.
#[test]
fn an_endpoint_over_tcp_has_no_address() -> TestResult {
    let request = Frame::ConnectRequest {
        control: Endpoint::TCP,
        data: Endpoint::TCP,
    };
    let block = "08 02 00 00 00 00 00 00";
    assert_eq!(
        request.encode()?,
        bytes(&format!("06 10 02 05 00 1a {block} {block} 04 04 02 00"))?
    );
    assert!(Endpoint::TCP.is_route_back());
    assert!(Endpoint::ROUTE_BACK.is_route_back());
    assert!(!hub().is_route_back());
    assert_eq!(KNXIP_PORT, 3671);
    Ok(())
}

/// What an interface says about itself: its name, its services, which of them
/// want a key, and its tunnels.
#[test]
fn an_interface_describes_itself() -> TestResult {
    let name = "4b 4e 58 20 49 50 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
                00 00 00";
    let device =
        format!("36 01 02 00 11 00 00 00 00 11 22 33 44 55 e0 00 17 0c 00 00 5e 00 53 01 {name}");
    let services = "0a 02 02 02 03 02 04 02 05 01";
    let secured = "04 06 04 01";
    // One is taken, one is free, and one is free and cannot be used.
    let tunnels = "10 07 00 f8 11 fa 00 06 11 fb 00 07 11 fc 00 01";
    let unknown = "04 fe 01 02";
    let body = format!("{device} {services} {unknown} {secured} {tunnels}");
    let mut answer = bytes("06 10 02 04 00 00")?;
    answer.extend(bytes(&body)?);
    answer[5] = u8::try_from(answer.len())?;
    let Frame::DescriptionResponse(description) = Frame::decode(&answer)? else {
        return Err("no description".into());
    };
    assert_eq!(
        description,
        Description {
            name: "KNX IP".to_owned(),
            address: Some(IndividualAddress::parse("1.1.0")?),
            serial: "001122334455".to_owned(),
            mac: "00:00:5e:00:53:01".to_owned(),
            services: vec![
                (Family::Core, 2),
                (Family::DeviceManagement, 2),
                (Family::Tunnelling, 2),
                (Family::Routing, 1),
            ],
            secured: vec![(Family::Tunnelling, 1)],
            tunnels: Some(Tunnels { all: 3, free: 1 }),
        }
    );
    assert!(description.offers(Family::Tunnelling));
    assert!(description.wants_key_for(Family::Tunnelling));
    assert!(!description.wants_key_for(Family::Routing));
    assert_eq!(
        Frame::decode(&Frame::DescriptionResponse(description.clone()).encode()?)?,
        Frame::DescriptionResponse(description.clone())
    );
    let found = Frame::SearchResponse {
        control: hub(),
        description,
    };
    assert_eq!(Frame::decode(&found.encode()?)?, found);
    Ok(())
}

/// The longer search asks for the blocks that say who wants a key.
#[test]
fn the_longer_search_asks_for_everything_that_is_used() -> TestResult {
    let search = Frame::SearchRequestExtended { answer_to: hub() };
    assert_eq!(
        search.encode()?,
        bytes("06 10 02 0b 00 14 08 01 c0 00 02 0a c3 50 06 04 01 02 06 07")?
    );
    assert_eq!(Frame::decode(&search.encode()?)?, search);
    Ok(())
}

/// A frame of the secured services is known for what it is and not opened.
#[test]
fn a_secured_frame_is_recognised() -> TestResult {
    for service in ["09 50", "09 51", "09 52", "09 53", "09 54", "09 55"] {
        let frame = bytes(&format!("06 10 {service} 00 08 00 00"))?;
        assert_eq!(Frame::decode(&frame)?, Frame::Secured, "{service}");
    }
    assert!(Frame::Secured.encode().is_err());
    Ok(())
}

#[test]
fn broken_frames_are_refused() -> TestResult {
    for text in [
        "",
        "06 10 02 0a 00",
        // Another length of the head, another version.
        "05 10 02 0a 00 08 07 00",
        "06 20 02 0a 00 08 07 00",
        // A service nobody has.
        "06 10 77 0a 00 08 07 00",
        // The length is another one.
        "06 10 02 0a 00 09 07 00",
        "06 10 02 0a 00 08 07",
        "06 10 02 0a 00 03 07 00",
        // Too short for what it is.
        "06 10 02 0a 00 07 07",
        "06 10 04 20 00 09 04 07 ff",
        "06 10 04 20 00 0c 05 07 ff 00 11 00",
        "06 10 04 21 00 09 04 07 ff",
        "06 10 05 31 00 08 04 00",
        "06 10 05 32 00 08 06 00",
        "06 10 02 03 00 08 08 01",
        "06 10 02 03 00 0e 08 05 c0 00 02 0a c3 50",
        "06 10 02 03 00 0e 07 01 c0 00 02 0a c3 50",
        // An answer that says yes and not to what.
        "06 10 02 06 00 08 07 00",
        "06 10 02 06 00 12 07 00 08 01 c0 00 02 0a c3 50 04 04",
        "06 10 02 06 00 14 07 00 08 01 c0 00 02 0a c3 50 04 03 11 fa",
        // A block that is longer than the frame, one that never ends.
        "06 10 02 04 00 08 36 01",
        "06 10 02 04 00 08 00 01",
        "06 10 02 04 00 08 01 01",
    ] {
        assert!(Frame::decode(&bytes(text)?).is_err(), "{text}");
    }
    Ok(())
}

/// A datagram may be longer than the frame in it.
#[test]
fn what_stands_behind_a_frame_is_passed_over() -> TestResult {
    let whole = bytes("06 10 04 20 00 0c 04 07 ff 00 11 00")?;
    let longer = [whole.as_slice(), &[0x00, 0x00, 0x06, 0x10]].concat();
    assert_eq!(Frame::decode(&longer)?, Frame::decode(&whole)?);
    Ok(())
}

/// A stream has frames behind one another, and parts of them.
#[test]
fn a_frame_in_a_stream_says_how_long_it_is() -> TestResult {
    let whole = bytes("06 10 02 0a 00 08 07 00 06 10")?;
    assert_eq!(Frame::length(&whole)?, Some(8));
    for part in 0..6 {
        assert_eq!(Frame::length(&whole[..part])?, None, "{part}");
    }
    assert!(Frame::length(&bytes("06 11 02 0a 00 08")?).is_err());
    assert!(Frame::length(&bytes("07 10 02 0a 00 08")?).is_err());
    assert!(Frame::length(&bytes("06 10 02 0a 00 05")?).is_err());
    Ok(())
}

fn telegram(
    service: GroupService,
    payload: Payload,
) -> Result<GroupTelegram, Box<dyn std::error::Error>> {
    Ok(GroupTelegram {
        source: IndividualAddress::parse("1.1.5")?,
        destination: GroupAddress::parse("1/2/3")?,
        service,
        payload,
    })
}

#[test]
fn a_group_telegram_in_cemi() -> TestResult {
    let cases = [
        (GroupService::Write, Payload::Small(1), "01 00 81"),
        (GroupService::Read, Payload::None, "01 00 00"),
        (
            GroupService::Response,
            Payload::Bytes(vec![0x0c, 0x1a]),
            "03 00 40 0c 1a",
        ),
    ];
    for (service, payload, rest) in cases {
        for (message, code) in [
            (Message::Request, "11"),
            (Message::Indication, "29"),
            (Message::Confirmation, "2e"),
        ] {
            let cemi = Cemi::new(message, telegram(service, payload.clone())?);
            let written = bytes(&format!("{code} 00 bc e0 11 05 0a 03 {rest}"))?;
            assert_eq!(cemi.encode()?, written);
            assert_eq!(Cemi::decode(&written)?, Heard::Group(cemi));
        }
    }
    Ok(())
}

/// An interface can say more in front of the telegram: when it came, say.
#[test]
fn what_stands_before_the_telegram_is_passed_over() -> TestResult {
    let written = bytes("29 04 04 02 12 34 bc d0 11 05 0a 03 01 00 81")?;
    let expected = Cemi::new(
        Message::Indication,
        telegram(GroupService::Write, Payload::Small(1))?,
    );
    assert_eq!(Cemi::decode(&written)?, Heard::Group(expected));
    Ok(())
}

/// The interface says that nobody on the bus has taken the telegram.
#[test]
fn a_confirmation_can_be_a_failure() -> TestResult {
    let Heard::Group(cemi) = Cemi::decode(&bytes("2e 00 bd e0 11 05 0a 03 01 00 81")?)? else {
        return Err("no group telegram".into());
    };
    assert!(cemi.failed);
    assert_eq!(cemi.encode()?, bytes("2e 00 bd e0 11 05 0a 03 01 00 81")?);
    Ok(())
}

/// What is on a bus besides the groups: devices that are set up, frames for
/// everybody, the monitor of the bus, services the home has no use for.
#[test]
fn other_messages_are_told_from_broken_ones() -> TestResult {
    for text in [
        // To one device.
        "29 00 b0 60 11 05 11 06 00 80",
        // To everybody.
        "29 00 b0 e0 11 05 00 00 01 01 00",
        // A property of a device, the monitor.
        "fc 00 0b 01 34 10 01",
        "2b 07 03 01 00 04 02 00 00 b0 11",
        // Another service of the application layer.
        "29 00 bc e0 11 05 0a 03 01 03 00",
        // A group telegram with a tag, in a long frame and in one of the usual kind.
        "29 00 3c e4 11 05 0a 03 01 04 81",
        "29 00 bc e4 11 05 0a 03 01 00 81",
        // The same in formats that nobody uses yet.
        "29 00 3c e1 11 05 0a 03 01 00 81",
        "29 00 3c ef 11 05 0a 03 01 00 81",
    ] {
        assert_eq!(Cemi::decode(&bytes(text)?)?, Heard::Other, "{text}");
    }
    Ok(())
}

/// A telegram with KNX Data Secure is not readable without the key.
#[test]
fn a_secured_telegram_is_recognised() -> TestResult {
    let secured = bytes("29 00 bc e0 11 05 0a 03 05 03 f1 10 00 00 00")?;
    assert_eq!(
        Cemi::decode(&secured)?,
        Heard::Secured(GroupAddress::parse("1/2/3")?)
    );
    Ok(())
}

#[test]
fn broken_messages_are_refused() -> TestResult {
    for text in [
        "",
        "29",
        "29 04 04 02",
        "29 00 bc e0 11 05 0a 03",
        "29 00 bc e0 11 05 0a 03 01",
        "29 00 bc e0 11 05 0a 03 01 00",
        // It says that it is longer, or shorter.
        "29 00 bc e0 11 05 0a 03 02 00 81",
        "29 00 bc e0 11 05 0a 03 01 00 81 00",
        // No payload at all belongs to a group.
        "29 00 bc e0 11 05 0a 03 00 00",
        // A question with a value in it.
        "29 00 bc e0 11 05 0a 03 02 00 00 01",
    ] {
        assert!(Cemi::decode(&bytes(text)?).is_err(), "{text}");
    }
    Ok(())
}
