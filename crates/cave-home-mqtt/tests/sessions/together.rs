// SPDX-License-Identifier: Apache-2.0
//! How much is kept for all clients together that are away.
//!
//! Each session has its limits, and there are at most 1000 of them. A client
//! that is subscribed to everything and does not come back fills its session,
//! and one that makes up a new client identifier each time leaves one such
//! session after the other: together that would be more than the memory of a
//! hub. So what is stored for all of them has a limit too, 256 MiB unless it is
//! set otherwise. At the limit the session ends that takes the most: a lamp
//! that has been away for a week with three messages is not in anybody's way.

use super::{HUB, TestResult, broker, connack, disconnect, hello, message, puback, subscribe};
use bytes::Bytes;
use cave_home_mqtt::broker::{Action, Broker};
use cave_home_mqtt::limits::{DEFAULT_MAX_STORED_BYTES, SessionLimits};
use cave_home_mqtt::packet::QoS::AtLeastOnce;
use cave_home_mqtt::v5::packet::{ConnectV5, PacketV5, PublishV5, Will};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use std::ops::Range;
use std::time::Instant;

/// A client that records what is on "recorder/<number>/...".
fn recorder(number: usize) -> String {
    format!("recorder-{number}")
}

fn connect(broker: &mut Broker, numbers: Range<usize>) {
    for number in numbers {
        broker.connect(hello(&recorder(number), 3600));
        let topics = format!("recorder/{number:02}/+");
        broker.handle(&recorder(number), subscribe(&topics, AtLeastOnce));
    }
}

/// These messages for one recorder: 1 MiB each, on topics of their own. A
/// message counts as a little more than its payload, so 255 of them are below
/// the limit and 256 above.
fn record(broker: &mut Broker, number: usize, messages: Range<usize>) -> Vec<Action> {
    let payload = Bytes::from(vec![0x5a; 1024 * 1024]);
    let mut actions = Vec::new();
    for index in messages {
        let topic = format!("recorder/{number:02}/{index:02}");
        let message = PublishV5 {
            payload: payload.clone(),
            ..message(&topic, AtLeastOnce, None, "")
        };
        let published = broker.publish_local(HUB, &message);
        actions.extend(published.map_or_else(|_| vec![], |(_, actions)| actions));
    }
    actions
}

/// A broker with a lamp that has been away longest and has three messages, and
/// with recorders that have left one after the other.
fn home(recorders: usize) -> Broker {
    let mut broker = broker();
    broker.connect_local("hub");
    broker.advance(Instant::now());
    broker.connect(hello("lamp", 3600));
    broker.handle("lamp", subscribe("lamp", AtLeastOnce));
    broker.network_disconnect("lamp");
    for payload in ["on", "off", "on"] {
        let message = message("lamp", AtLeastOnce, None, payload);
        assert!(broker.publish_local(HUB, &message).is_ok());
    }
    connect(&mut broker, 0..recorders);
    for number in 0..recorders {
        broker.network_disconnect(&recorder(number));
    }
    broker
}

/// Which of the recorders have a session.
fn stored(broker: &mut Broker, numbers: Range<usize>) -> Vec<usize> {
    let mut stored = Vec::new();
    for number in numbers {
        let connect = ConnectV5 {
            properties: vec![
                Property::SessionExpiryInterval(3600),
                Property::ReceiveMaximum(1),
            ],
            ..hello(&recorder(number), 3600)
        };
        let connack = connack(&recorder(number), true, vec![]);
        if broker.connect(connect).contains(&connack) {
            stored.push(number);
        }
    }
    stored
}

#[test]
fn the_session_that_takes_the_most_ends() {
    let mut broker = home(18);
    for number in 0..18 {
        record(&mut broker, number, 0..14);
    }
    // 252 MiB, and with three more it is 255.
    for number in [7, 3, 5] {
        record(&mut broker, number, 14..15);
    }
    assert_eq!(broker.session_count(), 1 + 1 + 18);
    // One more, and there are four that take 15. Of those the one ends whose
    // client has been away longest.
    record(&mut broker, 9, 14..15);
    assert_eq!(broker.session_count(), 1 + 1 + 17);
    let left: Vec<usize> = (0..18).filter(|number| *number != 3).collect();
    assert_eq!(stored(&mut broker, 0..18), left);
    let lamp = broker.connect(hello("lamp", 3600));
    assert_eq!(
        super::sent(&lamp[1..], "lamp"),
        ["#1 on", "#2 off", "#3 on"]
    );
    // The metrics count the messages that have gone with the session.
    assert_eq!(broker.metrics().deliveries_dropped, 15);
}

// ---- small limits ----------------------------------------------------------------------------

/// What a message with a payload of one byte on "t" counts as while it waits:
/// its place, twice the topic name with 32 bytes on top, and the payload with
/// twice 32.
const ONE: usize = 552 + 2 * 33 + 65;

/// A broker that stores no more than `max_stored_bytes`, with a client in its
/// process.
fn broker_with_room_for(max_stored_bytes: usize) -> Broker {
    let mut broker = broker();
    broker.connect_local("hub");
    broker.set_session_limits(SessionLimits {
        max_stored_bytes,
        ..SessionLimits::DEFAULT
    });
    broker
}

/// A lamp that is subscribed to "t" and loses its connection.
fn lamp_leaves(broker: &mut Broker, client_id: &str) {
    broker.connect(hello(client_id, 3600));
    broker.handle(client_id, subscribe("t", AtLeastOnce));
    broker.network_disconnect(client_id);
}

#[test]
fn at_the_limit_every_session_is_there_and_one_byte_above_it_one_is_not() -> TestResult {
    assert_eq!(DEFAULT_MAX_STORED_BYTES, 256 * 1024 * 1024);
    for (max_stored_bytes, left) in [
        (3 * ONE, 3),
        (3 * ONE - 1, 2),
        (2 * ONE, 2),
        (ONE, 1),
        // The limit is on messages. A session without any takes no room.
        (0, 0),
    ] {
        let mut broker = broker_with_room_for(max_stored_bytes);
        for client_id in ["a", "b", "c"] {
            lamp_leaves(&mut broker, client_id);
        }
        assert_eq!(broker.session_count(), 1 + 3);
        let message = message("t", AtLeastOnce, None, "x");
        let published = broker.publish_local(HUB, &message);
        assert_eq!(published.map_err(|reason| format!("{reason:?}"))?.0, 3);
        assert_eq!(broker.session_count(), 1 + left, "{max_stored_bytes}");
        // They take the same, so the ones away longest have gone.
        let back = broker.connect(hello("c", 3600));
        assert_eq!(back[0], connack("c", left > 0, vec![]));
    }
    Ok(())
}

/// Whoever is sent a message acknowledges it. How many messages there were.
fn acknowledge_all(broker: &mut Broker, actions: Vec<Action>) -> TestResult<usize> {
    let mut messages = 0;
    for action in actions {
        if let Action::Send {
            client_id,
            packet: PacketV5::Publish(message),
        } = action
        {
            let id = message.packet_id.ok_or("no packet identifier")?;
            assert_eq!(broker.handle(&client_id, puback(id)), []);
            messages += 1;
        }
    }
    Ok(messages)
}

/// Six lamps that come and go while there are messages, in an order that is
/// mixed up and always the same, next to a plain list of who has left with how
/// many messages. There is room for ten.
#[test]
fn whoever_comes_and_goes_the_messages_are_counted() -> TestResult {
    const ROOM: usize = 10;
    let mut broker = broker_with_room_for(ROOM * ONE);
    let mut connected: Vec<String> = Vec::new();
    // In the order in which they left.
    let mut away: Vec<(String, usize)> = Vec::new();
    let mut state: u64 = 2026;
    let mut next = |below: u64| {
        // Knuth's MMIX generator; the high bits are the good ones.
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % below
    };
    let (mut returned, mut ended) = (0, 0);
    for _ in 0..20_000 {
        let client_id = format!("lamp-{}", next(6));
        if next(3) == 0 {
            let message = message("t", AtLeastOnce, None, "x");
            let published = broker.publish_local(HUB, &message);
            let (subscribers, actions) = published.map_err(|reason| format!("{reason:?}"))?;
            assert_eq!(subscribers, connected.len() + away.len());
            assert_eq!(acknowledge_all(&mut broker, actions)?, connected.len());
            for (_, messages) in &mut away {
                *messages += 1;
            }
            while away.iter().map(|(_, messages)| messages).sum::<usize>() > ROOM {
                let most = away.iter().map(|(_, messages)| *messages).max();
                let at = away
                    .iter()
                    .position(|(_, messages)| Some(*messages) == most);
                away.remove(at.ok_or("nobody is away")?);
                ended += 1;
            }
        } else if let Some(at) = connected.iter().position(|id| *id == client_id) {
            connected.remove(at);
            broker.network_disconnect(&client_id);
            away.push((client_id, 0));
        } else {
            let at = away.iter().position(|(id, _)| *id == client_id);
            let messages = at.map(|at| away.remove(at).1);
            let actions = broker.connect(hello(&client_id, 3600));
            assert_eq!(actions[0], connack(&client_id, messages.is_some(), vec![]));
            let taken = acknowledge_all(&mut broker, actions)?;
            assert_eq!(taken, messages.unwrap_or(0));
            returned += taken;
            if messages.is_none() {
                broker.handle(&client_id, subscribe("t", AtLeastOnce));
            }
            connected.push(client_id);
        }
        assert_eq!(broker.session_count(), 1 + connected.len() + away.len());
    }
    // Both have happened often.
    assert!(returned > 1000 && ended > 1000, "{returned}, {ended}");
    Ok(())
}

// ---- what counts -----------------------------------------------------------------------------

/// What a client has been sent and has not acknowledged is kept as well, up to
/// 8 MiB. It is stored from the moment at which the client leaves.
#[test]
fn messages_that_were_under_way_count_as_well() {
    let mut broker = home(16);
    for number in 0..16 {
        record(&mut broker, number, 0..15);
    }
    // 240 MiB. The next one has 15 as well, of which it has been sent 7.
    connect(&mut broker, 16..18);
    let sent = record(&mut broker, 16, 0..15);
    assert_eq!(sent.len(), 7);
    broker.network_disconnect(&recorder(16));
    assert_eq!(broker.session_count(), 1 + 1 + 18);
    // And one that brings a single one with it is too much.
    assert_eq!(record(&mut broker, 17, 0..1).len(), 1);
    assert_eq!(broker.session_count(), 1 + 1 + 18);
    broker.network_disconnect(&recorder(17));
    assert_eq!(broker.session_count(), 1 + 1 + 17);
    let left: Vec<usize> = (1..18).collect();
    assert_eq!(stored(&mut broker, 0..18), left);
}

/// What is kept for clients that are connected is not stored: whoever is back
/// makes room, and so does a session that ends.
#[test]
fn whoever_comes_back_makes_room() {
    let mut broker = home(21);
    for number in 0..17 {
        record(&mut broker, number, 0..15);
    }
    // 255 MiB. One comes back, one begins a new session, and one comes back to
    // end it: 210 MiB.
    connect(&mut broker, 0..1);
    broker.connect(ConnectV5 {
        clean_start: true,
        ..hello(&recorder(1), 3600)
    });
    connect(&mut broker, 2..3);
    broker.handle(&recorder(2), disconnect(ReasonCode::Success, Some(0)));
    for number in 17..20 {
        record(&mut broker, number, 0..15);
    }
    // 255 MiB again, and one more.
    assert_eq!(broker.session_count(), 1 + 1 + 20);
    record(&mut broker, 20, 0..1);
    assert_eq!(broker.session_count(), 1 + 1 + 19);
    let left: Vec<usize> = (4..21).collect();
    assert_eq!(stored(&mut broker, 3..21), left);
}

/// As when there are too many sessions: a Will that was held back is published
/// when its session has to go.
#[test]
fn a_session_that_takes_the_most_leaves_its_will() {
    let mut broker = home(19);
    broker.connect(hello("panel", 0));
    broker.handle("panel", subscribe("status", AtLeastOnce));
    broker.connect(ConnectV5 {
        will: Some(Will {
            topic: "status".to_owned(),
            payload: Bytes::from_static(b"gone"),
            qos: AtLeastOnce,
            retain: false,
            properties: vec![Property::WillDelayInterval(30)],
        }),
        ..hello(&recorder(0), 3600)
    });
    assert_eq!(broker.network_disconnect(&recorder(0)), []);
    assert_eq!(record(&mut broker, 0, 0..15), []);
    for number in 1..18 {
        assert_eq!(record(&mut broker, number, 0..14), []);
    }
    // 253 MiB, and 256 with these.
    assert_eq!(record(&mut broker, 18, 0..2), []);
    let actions = record(&mut broker, 18, 2..3);
    assert_eq!(super::sent(&actions, "panel"), ["#1 gone"]);
    assert_eq!(stored(&mut broker, 0..2), [1]);
}
