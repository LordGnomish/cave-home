// SPDX-License-Identifier: Apache-2.0
//! The retained messages of a server that is given more of them than it keeps.
//!
//! Which ones are kept is a matter of the broker and tested in the program
//! `retained`.

use super::{
    Home, PINGREQ, PINGRESP, TestError, TestResult, VERSIONS, Version, accepted, open_broker,
};
use cave_home_mqtt::limits::RetainedLimits;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{DEFAULT_MAX_RETAINED_BYTES, DEFAULT_MAX_RETAINED_MESSAGES, Server};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use tokio::net::TcpListener;

/// So many are kept.
const LIMIT: usize = 10_000;

/// So many are published. Sent at once at `QoS` 0, they would not fit into the
/// queue of a connection, and it would be closed.
const PUBLISHED: usize = 50_000;

/// The first header byte of a PUBLISH at `QoS` 0 with RETAIN 1 (§3.3.1).
pub const RETAINED: u8 = 0x31;

#[tokio::test]
async fn a_device_that_subscribes_to_everything_is_sent_all_that_is_kept() -> TestResult {
    let home = Home::new().await?;
    let publisher = home.hub.publisher();
    let topic = |number: usize| format!("sensor/{number:05}/temperature");
    for number in 0..PUBLISHED {
        publisher
            .publish_retained(&topic(number), "21.5", QoS::AtLeastOnce)
            .await?;
    }
    for version in VERSIONS {
        let (mut panel, _) = home.accepted(&version.connect("panel")).await?;
        panel.subscribe(version, "#", 0).await?;
        // The answer to this comes behind all of them.
        panel.send(&PINGREQ).await?;
        let mut kept = BTreeSet::new();
        loop {
            let message = panel.next().await?.ok_or("the connection is closed")?;
            if message == PINGRESP {
                break;
            }
            // The number is in the topic name, which begins with the fifth byte.
            let number = message.get(11..16).ok_or("no number")?;
            let number = std::str::from_utf8(number)?.parse()?;
            let expected = version.publish(RETAINED, &topic(number), None, b"21.5");
            assert_eq!(message, expected, "{version:?}");
            assert!(kept.insert(number), "{number} came twice");
        }
        assert_eq!(kept.len(), LIMIT, "{version:?}");
        // The first ones are there, and none of those that came later.
        assert_eq!(kept.last(), Some(&(LIMIT - 1)), "{version:?}");
    }
    Ok(())
}

/// How many retained messages a client of `server` is sent that subscribes to
/// everything.
async fn kept(server: SocketAddr, version: Version) -> Result<usize, TestError> {
    let (mut panel, _) = accepted(server, &version.connect("panel")).await?;
    panel.subscribe(version, "#", 0).await?;
    panel.send(&PINGREQ).await?;
    let mut kept = 0;
    while panel.next().await?.ok_or("the connection is closed")? != PINGRESP {
        kept += 1;
    }
    Ok(kept)
}

#[tokio::test]
async fn the_number_and_the_memory_of_retained_messages_can_be_set() -> TestResult {
    let server = Server::new(open_broker());
    assert_eq!(
        server.max_retained_messages(),
        DEFAULT_MAX_RETAINED_MESSAGES
    );
    assert_eq!(server.max_retained_messages(), 10_000);
    assert_eq!(server.max_retained_bytes(), DEFAULT_MAX_RETAINED_BYTES);
    assert_eq!(server.max_retained_bytes(), 16 * 1024 * 1024);
    // The broker may have been given limits of its own.
    let mut broker = open_broker();
    broker.set_retained_limits(RetainedLimits {
        max_messages: 7,
        max_bytes: 70_000,
    });
    let server = Server::new(broker);
    assert_eq!(server.max_retained_messages(), 7);
    assert_eq!(server.max_retained_bytes(), 70_000);

    // Each of these messages counts as 552 bytes, twice 33 for the topic name
    // and 65 for the payload, and one of sixteen parts is not for new topics.
    let one = 552 + 2 * 33 + 65;
    let default = || Server::new(open_broker());
    for (server, expected) in [
        (default().with_max_retained_messages(3), 3),
        (default().with_max_retained_messages(0), 0),
        (default().with_max_retained_bytes(16 * one), 15),
        (default().with_max_retained_bytes(16 * one - 2), 14),
        (default().with_max_retained_bytes(0), 0),
    ] {
        // Whoever connects first: the client inside the process.
        let home = Home::of(server).await?;
        for topic in 'a'..='z' {
            let publisher = home.hub.publisher();
            publisher
                .publish_retained(&topic.to_string(), "1", QoS::AtLeastOnce)
                .await?;
        }
        for version in VERSIONS {
            let kept = kept(home.address, version).await?;
            assert_eq!(kept, expected, "{version:?}");
        }
    }
    Ok(())
}

/// They come to the broker with whoever connects first, and that can be a device:
/// a server need not have a client of its own.
#[tokio::test]
async fn the_limits_hold_where_there_are_only_devices() -> TestResult {
    for version in VERSIONS {
        let server = Server::new(open_broker()).with_max_retained_messages(3);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        tokio::spawn(async move { server.serve_tcp(listener).await });
        let (mut radio, _) = accepted(address, &version.connect("radio")).await?;
        for topic in 'a'..='z' {
            let report = version.publish(RETAINED, &topic.to_string(), None, b"1");
            radio.send(&report).await?;
        }
        radio.expect_nothing().await?;
        assert_eq!(kept(address, version).await?, 3, "{version:?}");
    }
    Ok(())
}

/// Filters that overlap bring every message once each (5.0 §3.8.4), which can
/// be more than fits into the queue of a connection. What is kept is sent all the
/// same, and a copy that does not fit is left out.
#[tokio::test]
async fn filters_that_overlap_do_not_cost_a_device_its_connection() -> TestResult {
    const KEPT: usize = 1000;
    for version in VERSIONS {
        for is_one_packet in [true, false] {
            // A message counts as about 360 bytes in the queue. All of them fit
            // once, and not twice.
            let server = Server::new(open_broker()).with_max_queued_bytes(400_000);
            let home = Home::of(server).await?;
            let publisher = home.hub.publisher();
            for number in 0..KEPT {
                publisher
                    .publish_retained(&format!("a/{number}"), "21.5", QoS::AtLeastOnce)
                    .await?;
            }
            let (mut panel, _) = home.accepted(&version.connect("panel")).await?;
            let filters = &["#", "a/#", "a/+", "+/#", "+/+"][..];
            // §3.8.3: any number of filters in one packet.
            let body = |filters: &[&str]| {
                let head = [&[0x00, 0x01], version.no_properties()].concat();
                let filters = filters.iter();
                let filters: Vec<u8> = filters
                    .flat_map(|filter| [super::field(filter.as_bytes()), vec![0]].concat())
                    .collect();
                super::packet(0x82, &[head, filters].concat())
            };
            if is_one_packet {
                panel.send(&body(filters)).await?;
            } else {
                for filter in filters {
                    panel.send(&body(&[filter])).await?;
                }
            }
            // Others go on, and the panel is still to hear them.
            publisher.publish("a/now", "1", QoS::AtLeastOnce).await?;
            panel.send(&PINGREQ).await?;
            let mut topics = BTreeSet::new();
            let mut messages = 0;
            loop {
                let packet = panel.next().await?.ok_or("the connection is closed")?;
                if packet == PINGRESP {
                    break;
                }
                if packet[0] == RETAINED {
                    messages += 1;
                    topics.insert(packet);
                }
            }
            assert_eq!(topics.len(), KEPT, "{version:?} {is_one_packet}");
            assert!((KEPT..=5 * KEPT).contains(&messages), "{messages}");
        }
    }
    Ok(())
}

/// Where there is room for every message and not for all copies, no message is
/// missing, whatever the order of the filters; and the room is free again when
/// the client has read them.
#[tokio::test]
async fn the_copies_are_what_is_left_out() -> TestResult {
    for version in VERSIONS {
        // Room for about 1100 of these messages.
        let server = Server::new(open_broker()).with_max_queued_bytes(400_000);
        let home = Home::of(server).await?;
        let publisher = home.hub.publisher();
        for number in 0..1000 {
            let topic = format!("{}/{number}", ["a", "b"][number % 2]);
            publisher
                .publish_retained(&topic, "21.5", QoS::AtLeastOnce)
                .await?;
        }
        let (mut panel, _) = home.accepted(&version.connect("panel")).await?;
        let head = [&[0x00, 0x01], version.no_properties()].concat();
        let filters = [super::field(b"a/#"), vec![0], super::field(b"#"), vec![0]].concat();
        let subscribe = super::packet(0x82, &[head, filters].concat());
        for _ in 0..3 {
            panel.send(&subscribe).await?;
            panel.send(&PINGREQ).await?;
            let mut topics = BTreeSet::new();
            loop {
                let packet = panel.next().await?.ok_or("the connection is closed")?;
                if packet == PINGRESP {
                    break;
                }
                if packet[0] == RETAINED {
                    topics.insert(packet);
                }
            }
            assert_eq!(topics.len(), 1000, "{version:?}");
        }
    }
    Ok(())
}
