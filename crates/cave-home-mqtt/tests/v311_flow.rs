//! MQTT 3.1.1 clients against the broker decision core, without sockets.
//!
//! The listeners (feature `runtime`, which the workspace build does not
//! enable) wrap three calls around the broker for a 3.1.1 connection:
//! `connect_packet` + `ConnectV311::into_v5` for the first frame,
//! `client_packet` for every later one and `server_frame` for every packet
//! the broker sends. This file makes the same calls in the same order, so
//! the way from 3.1.1 bytes through the broker back to 3.1.1 bytes is
//! tested in the default build. The bytes are written out from the packet
//! layouts of the OASIS Standard "MQTT Version 3.1.1"; section numbers and
//! `[MQTT-x.y.z-n]` statements refer to it.

use cave_home_mqtt::broker::auth::{AclAction, Authenticator};
use cave_home_mqtt::broker::{Action, Broker, BrokerConfig};
use cave_home_mqtt::v5::packet::{ConnAckV5, PacketV5};
use cave_home_mqtt::v311::{client_packet, connect_packet, server_frame};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// What reaches the 3.1.1 connections: `(client identifier, frame)`, with
/// `None` for a connection that is closed.
type Wire = Vec<(String, Option<Vec<u8>>)>;

fn wire(actions: Vec<Action>) -> Wire {
    let frame = |packet: &PacketV5| server_frame(packet).map(|bytes| bytes.to_vec());
    actions
        .into_iter()
        .map(|action| match action {
            Action::Send { client_id, packet } => (client_id, frame(&packet)),
            Action::Drop { client_id, .. } => (client_id, None),
        })
        .collect()
}

/// A frame for `client_id`.
fn to(client_id: &str, frame: &[u8]) -> (String, Option<Vec<u8>>) {
    (client_id.to_owned(), Some(frame.to_vec()))
}

/// The first frame of a connection. A CONNECT the 3.1.1 layer refuses by
/// itself is answered under the empty client identifier.
fn connect(broker: &mut Broker, frame: &[u8]) -> Result<Wire, TestError> {
    match connect_packet(frame)?.into_v5() {
        Ok(connect) => Ok(wire(broker.connect(connect))),
        Err(reason_code) => {
            let refusal = PacketV5::ConnAck(ConnAckV5 {
                session_present: false,
                reason_code,
                properties: vec![],
            });
            let frame = server_frame(&refusal).map(|bytes| bytes.to_vec());
            Ok(vec![(String::new(), frame), (String::new(), None)])
        }
    }
}

/// A later frame of the connection of `client_id`.
fn send(broker: &mut Broker, client_id: &str, frame: &[u8]) -> Result<Wire, TestError> {
    Ok(wire(broker.handle(client_id, client_packet(frame)?)))
}

/// §3.1 CONNECT at level 4 with keep alive 0; `rest` is the payload after
/// the client identifier.
fn hello(flags: u8, client_id: &str, rest: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x10, 0, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, flags];
    frame.extend_from_slice(&[0x00, 0x00, 0x00]);
    frame.push(u8::try_from(client_id.len()).unwrap_or(u8::MAX));
    frame.extend_from_slice(client_id.as_bytes());
    frame.extend_from_slice(rest);
    frame[1] = u8::try_from(frame.len() - 2).unwrap_or(u8::MAX);
    frame
}

fn open_broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Broker::new(BrokerConfig::default(), auth)
}

const ACCEPTED: [u8; 4] = [0x20, 0x02, 0x00, 0x00];
/// SUBSCRIBE, packet identifier 1, filter "t/#" at `QoS` 1, and its SUBACK.
const SUBSCRIBE: [u8; 10] = [0x82, 0x08, 0x00, 0x01, 0x00, 0x03, b't', b'/', b'#', 0x01];
const SUBACK: [u8; 5] = [0x90, 0x03, 0x00, 0x01, 0x01];

#[test]
fn clean_session_0_resumes_and_clean_session_1_discards() -> TestResult {
    let mut broker = open_broker();
    // [MQTT-3.2.2-3] nothing stored yet.
    assert_eq!(
        connect(&mut broker, &hello(0x00, "c", &[]))?,
        [to("c", &ACCEPTED)]
    );
    assert_eq!(send(&mut broker, "c", &SUBSCRIBE)?, [to("c", &SUBACK)]);
    assert_eq!(wire(broker.network_disconnect("c")), []);

    // [MQTT-3.1.2-5] a QoS 1 PUBLISH (packet identifier 9) is kept for it.
    assert_eq!(
        connect(&mut broker, &hello(0x02, "p", &[]))?,
        [to("p", &ACCEPTED)]
    );
    let message = [0x32, 0x08, 0x00, 0x03, b't', b'/', b'a', 0x00, 0x09, b'x'];
    assert_eq!(
        send(&mut broker, "p", &message[..])?,
        [to("p", &[0x40, 0x02, 0x00, 0x09])]
    );

    // [MQTT-3.1.2-4] [MQTT-3.2.2-2] Session Present 1, then the message
    // under a packet identifier of the broker's.
    let resumed = connect(&mut broker, &hello(0x00, "c", &[]))?;
    let [(_, Some(connack)), (_, Some(queued))] = resumed.as_slice() else {
        return Err(format!("expected CONNACK and PUBLISH, got {resumed:02x?}").into());
    };
    assert_eq!(connack, &[0x20, 0x02, 0x01, 0x00]);
    assert_eq!(queued[..7], [0x32, 0x08, 0x00, 0x03, b't', b'/', b'a']);
    assert_ne!(queued[7..9], [0x00, 0x00]);
    assert_eq!(queued[9..], [b'x']);

    // [MQTT-3.2.2-1] [MQTT-3.1.2-6] Clean Session 1 discards it for good.
    assert_eq!(wire(broker.network_disconnect("c")), []);
    assert_eq!(
        connect(&mut broker, &hello(0x02, "c", &[]))?,
        [to("c", &ACCEPTED)]
    );
    assert_eq!(wire(broker.network_disconnect("c")), []);
    assert_eq!(
        connect(&mut broker, &hello(0x00, "c", &[]))?,
        [to("c", &ACCEPTED)]
    );
    assert_eq!(
        send(&mut broker, "p", &message[..])?,
        [to("p", &[0x40, 0x02, 0x00, 0x09])]
    );
    Ok(())
}

#[test]
fn connect_is_refused_with_the_return_codes_of_table_3_1() -> TestResult {
    let mut auth = Authenticator::default();
    auth.set_default_allow(true);
    auth.add_user("anna", b"secret");
    let mut broker = Broker::new(BrokerConfig::default(), auth);
    let frames = |wire: Wire| wire.into_iter().map(|(_, frame)| frame).collect::<Vec<_>>();
    let refused = |code: u8| vec![Some(vec![0x20, 0x02, 0x00, code]), None];
    let anna = [0x00, 0x04, b'a', b'n', b'n', b'a'];
    let right = [&anna[..], &[0x00, 0x06], b"secret"].concat();
    let wrong = [&anna[..], &[0x00, 0x05], b"wrong"].concat();

    // 0x04: the broker's decision on the credentials.
    assert_eq!(
        frames(connect(&mut broker, &hello(0x02, "c", &[]))?),
        refused(4)
    );
    assert_eq!(
        frames(connect(&mut broker, &hello(0xc2, "c", &wrong))?),
        refused(4)
    );
    // 0x02: [MQTT-3.1.3-8], decided before the broker is asked.
    assert_eq!(
        frames(connect(&mut broker, &hello(0xc0, "", &right))?),
        refused(2)
    );
    assert_eq!(broker.session_count(), 0);
    // 0x00, and [MQTT-3.1.3-6] an identifier assigned by the broker.
    assert_eq!(
        connect(&mut broker, &hello(0xc2, "c", &right))?,
        [to("c", &ACCEPTED)]
    );
    let unnamed = frames(connect(&mut broker, &hello(0xc2, "", &right))?);
    assert_eq!(unnamed, [Some(ACCEPTED.to_vec())]);
    assert_eq!(broker.session_count(), 2);
    Ok(())
}

#[test]
fn qos2_publish_runs_both_handshakes_in_3_1_1_packets() -> TestResult {
    let mut broker = open_broker();
    connect(&mut broker, &hello(0x02, "s", &[]))?;
    // SUBSCRIBE "t/#" at QoS 2.
    let subscribe = [0x82, 0x08, 0x00, 0x01, 0x00, 0x03, b't', b'/', b'#', 0x02];
    assert_eq!(
        send(&mut broker, "s", &subscribe[..])?,
        [to("s", &[0x90, 0x03, 0x00, 0x01, 0x02])]
    );
    connect(&mut broker, &hello(0x02, "p", &[]))?;

    // PUBLISH at QoS 2, packet identifier 7: forwarded, then PUBREC.
    let message = [0x34, 0x08, 0x00, 0x03, b't', b'/', b'a', 0x00, 0x07, b'x'];
    let routed = send(&mut broker, "p", &message[..])?;
    let [(subscriber, Some(delivery)), acknowledgement] = routed.as_slice() else {
        return Err(format!("expected PUBLISH and PUBREC, got {routed:02x?}").into());
    };
    assert_eq!(subscriber, "s");
    assert_eq!(delivery[..7], message[..7]);
    assert_eq!(delivery[9..], [b'x']);
    assert_eq!(acknowledgement, &to("p", &[0x50, 0x02, 0x00, 0x07]));
    // PUBREL -> PUBCOMP for the publisher.
    assert_eq!(
        send(&mut broker, "p", &[0x62, 0x02, 0x00, 0x07])?,
        [to("p", &[0x70, 0x02, 0x00, 0x07])]
    );
    // PUBREC -> PUBREL, then PUBCOMP, for the subscriber.
    let (high, low) = (delivery[7], delivery[8]);
    assert_eq!(
        send(&mut broker, "s", &[0x50, 0x02, high, low])?,
        [to("s", &[0x62, 0x02, high, low])]
    );
    assert_eq!(send(&mut broker, "s", &[0x70, 0x02, high, low])?, []);
    Ok(())
}

#[test]
fn the_will_is_published_and_retained_unless_disconnect_discards_it() -> TestResult {
    let mut broker = open_broker();
    connect(&mut broker, &hello(0x02, "s", &[]))?;
    assert_eq!(send(&mut broker, "s", &SUBSCRIBE)?, [to("s", &SUBACK)]);
    // Connect Flags 0x26: Will Retain, Will Flag, Clean Session; Will Topic
    // "t/w", Will Message "bye".
    let will = [0x00, 0x03, b't', b'/', b'w', 0x00, 0x03, b'b', b'y', b'e'];
    let published = [0x30, 0x08, 0x00, 0x03, b't', b'/', b'w', b'b', b'y', b'e'];

    // [MQTT-3.14.4-3] DISCONNECT first: nothing is published.
    connect(&mut broker, &hello(0x26, "w", &will))?;
    assert_eq!(send(&mut broker, "w", &[0xe0, 0x00])?, []);
    assert_eq!(wire(broker.network_disconnect("w")), []);
    assert_eq!(broker.retained_count(), 0);

    // [MQTT-3.1.2-8] the connection is lost: published, with RETAIN 0 for
    // the established subscription [MQTT-3.3.1-9].
    connect(&mut broker, &hello(0x26, "w", &will))?;
    assert_eq!(wire(broker.network_disconnect("w")), [to("s", &published)]);
    // [MQTT-3.1.2-17] [MQTT-3.3.1-8] and retained for a new subscription.
    connect(&mut broker, &hello(0x02, "late", &[]))?;
    let mut retained = published;
    retained[0] = 0x31;
    assert_eq!(
        send(&mut broker, "late", &SUBSCRIBE)?,
        [to("late", &SUBACK), to("late", &retained)]
    );
    Ok(())
}

#[test]
fn the_will_is_published_when_the_session_is_taken_over() -> TestResult {
    // Will Topic "t/w", Will Message "bye", and the PUBLISH that carries
    // them to the subscriber of "t/#".
    let will = [0x00, 0x03, b't', b'/', b'w', 0x00, 0x03, b'b', b'y', b'e'];
    let published = [0x30, 0x08, 0x00, 0x03, b't', b'/', b'w', b'b', b'y', b'e'];
    // Connect Flags: Will Flag is 0x04, Clean Session 0x02. The CONNACK
    // that follows a stored session has Session Present 1.
    for (first, second, connack) in [
        (0x06, 0x02, ACCEPTED),
        (0x04, 0x00, [0x20, 0x02, 0x01, 0x00]),
        (0x04, 0x02, ACCEPTED),
    ] {
        let mut broker = open_broker();
        connect(&mut broker, &hello(0x02, "s", &[]))?;
        assert_eq!(send(&mut broker, "s", &SUBSCRIBE)?, [to("s", &SUBACK)]);
        connect(&mut broker, &hello(first, "w", &will))?;
        // [MQTT-3.1.4-2]: "the Server MUST disconnect the existing Client",
        // and [MQTT-3.1.2-8]: "The Will Message MUST be published when the
        // Network Connection is subsequently closed unless the Will Message
        // has been deleted by the Server on receipt of a DISCONNECT Packet".
        // [MQTT-3.2.0-1]: the CONNACK is the first packet for the new
        // connection.
        assert_eq!(
            connect(&mut broker, &hello(second, "w", &[]))?,
            [
                ("w".to_owned(), None),
                to("w", &connack),
                to("s", &published)
            ],
            "{first:#04x} taken over by {second:#04x}"
        );
        // Once: the new connection has no Will.
        assert_eq!(wire(broker.network_disconnect("w")), []);
    }
    Ok(())
}

// ---- a takeover and the session of the existing client ([MQTT-3.1.2-6], [MQTT-3.1.4-2]) ----

/// PUBLISH of "on" to "t/x" at `QoS` 1 with packet identifier 9, as the
/// client "p" sends it, and its PUBACK.
const MESSAGE: [u8; 11] = [
    0x32, 0x09, 0x00, 0x03, b't', b'/', b'x', 0x00, 0x09, b'o', b'n',
];
const MESSAGE_ACK: [u8; 4] = [0x40, 0x02, 0x00, 0x09];
/// [`MESSAGE`] as a subscriber of "t/#" is sent it under the first packet
/// identifier of its session.
const DELIVERY: [u8; 11] = [
    0x32, 0x09, 0x00, 0x03, b't', b'/', b'x', 0x00, 0x01, b'o', b'n',
];

/// A broker with the client "p", and with "c" connected with the Connect
/// Flags `flags` and subscribed to "t/#" at `QoS` 1.
fn broker_with_subscriber(flags: u8) -> Result<Broker, TestError> {
    let mut broker = open_broker();
    connect(&mut broker, &hello(0x02, "p", &[]))?;
    connect(&mut broker, &hello(flags, "c", &[]))?;
    assert_eq!(send(&mut broker, "c", &SUBSCRIBE)?, [to("c", &SUBACK)]);
    Ok(broker)
}

#[test]
fn a_takeover_ends_a_session_that_was_started_with_clean_session_1() -> TestResult {
    // [MQTT-3.1.2-6]: "If CleanSession is set to 1, the Client and Server
    // MUST discard any previous Session and start a new one. This Session
    // lasts as long as the Network Connection. State data associated with
    // this Session MUST NOT be reused in any subsequent Session".
    // [MQTT-3.1.4-2]: "the Server MUST disconnect the existing Client", and
    // with that network connection its session is over.
    let mut broker = broker_with_subscriber(0x02)?;
    // The first connection is sent a message and does not acknowledge it.
    assert_eq!(
        send(&mut broker, "p", &MESSAGE)?,
        [to("c", &DELIVERY), to("p", &MESSAGE_ACK)]
    );

    // CleanSession 0 on the new connection finds nothing stored.
    // [MQTT-3.2.2-3]: "If the Server does not have stored Session state, it
    // MUST set Session Present to 0 in the CONNACK packet." The message is
    // not sent again.
    assert_eq!(
        connect(&mut broker, &hello(0x00, "c", &[]))?,
        [("c".to_owned(), None), to("c", &ACCEPTED)]
    );
    // Nor is the subscription reused: the same message reaches nobody now.
    assert_eq!(send(&mut broker, "p", &MESSAGE)?, [to("p", &MESSAGE_ACK)]);
    assert_eq!(broker.session_count(), 2);
    Ok(())
}

#[test]
fn the_subscriptions_of_a_clean_session_are_not_reused_after_a_takeover() -> TestResult {
    // [MQTT-3.1.2-6]: "State data associated with this Session MUST NOT be
    // reused in any subsequent Session".
    let mut broker = broker_with_subscriber(0x02)?;
    connect(&mut broker, &hello(0x00, "c", &[]))?;
    assert_eq!(send(&mut broker, "p", &MESSAGE)?, [to("p", &MESSAGE_ACK)]);
    // The new session is one that outlasts its connection (CleanSession 0),
    // with what the new connection subscribes to.
    assert_eq!(send(&mut broker, "c", &SUBSCRIBE)?, [to("c", &SUBACK)]);
    assert_eq!(wire(broker.network_disconnect("c")), []);
    assert_eq!(broker.session_count(), 2);
    Ok(())
}

#[test]
fn a_takeover_continues_a_session_that_was_started_with_clean_session_0() -> TestResult {
    // [MQTT-3.2.2-2]: "If the Server has stored Session state, it MUST set
    // Session Present to 1 in the CONNACK packet". A session started with
    // CleanSession 0 does not end with its network connection.
    let mut broker = broker_with_subscriber(0x00)?;
    assert_eq!(
        connect(&mut broker, &hello(0x00, "c", &[]))?,
        [("c".to_owned(), None), to("c", &[0x20, 0x02, 0x01, 0x00])]
    );
    // Its subscription is served on the new connection.
    assert_eq!(
        send(&mut broker, "p", &MESSAGE)?,
        [to("c", &DELIVERY), to("p", &MESSAGE_ACK)]
    );
    Ok(())
}

#[test]
fn the_will_is_published_once_when_the_takeover_ends_a_clean_session() -> TestResult {
    // Will Topic "t/w", Will Message "bye", and the PUBLISH that carries
    // them to a subscriber of "t/#".
    let will = [0x00, 0x03, b't', b'/', b'w', 0x00, 0x03, b'b', b'y', b'e'];
    let published = [0x30, 0x08, 0x00, 0x03, b't', b'/', b'w', b'b', b'y', b'e'];
    let mut broker = open_broker();
    connect(&mut broker, &hello(0x02, "s", &[]))?;
    assert_eq!(send(&mut broker, "s", &SUBSCRIBE)?, [to("s", &SUBACK)]);
    // Connect Flags 0x06: Will Flag and CleanSession 1. The session of "w"
    // is itself subscribed to the topic of its Will.
    connect(&mut broker, &hello(0x06, "w", &will))?;
    assert_eq!(send(&mut broker, "w", &SUBSCRIBE)?, [to("w", &SUBACK)]);

    // [MQTT-3.1.2-8]: "The Will Message MUST be published when the Network
    // Connection is subsequently closed unless the Will Message has been
    // deleted by the Server on receipt of a DISCONNECT Packet". It goes to
    // "s" and not to the new connection of "w": that subscription was state
    // of the session that is over ([MQTT-3.1.2-6]), and the CONNACK has
    // Session Present 0 ([MQTT-3.2.2-3]).
    assert_eq!(
        connect(&mut broker, &hello(0x00, "w", &[]))?,
        [
            ("w".to_owned(), None),
            to("w", &ACCEPTED),
            to("s", &published)
        ]
    );
    // Once: the new connection has no Will.
    assert_eq!(wire(broker.network_disconnect("w")), []);
    Ok(())
}

#[test]
fn refusals_of_the_broker_fit_into_3_1_1_packets() -> TestResult {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.allow_any(AclAction::Subscribe, "open/#");
    let mut broker = Broker::new(BrokerConfig::default(), auth);
    connect(&mut broker, &hello(0x02, "c", &[]))?;
    // SUBSCRIBE "open/a" at QoS 2 and "shut/a" at QoS 0: §3.9.3 0x02, 0x80.
    let mut subscribe = vec![0x82, 0x14, 0x00, 0x05, 0x00, 0x06];
    subscribe.extend_from_slice(b"open/a\x02\x00\x06shut/a\x00");
    assert_eq!(
        send(&mut broker, "c", &subscribe)?,
        [to("c", &[0x90, 0x04, 0x00, 0x05, 0x02, 0x80])]
    );
    // [MQTT-3.3.5-2] a PUBLISH nobody may make is acknowledged all the same.
    let message = [
        0x32, 0x09, 0x00, 0x05, b's', b'h', b'u', b't', b'/', 0x00, 0x03,
    ];
    assert_eq!(
        send(&mut broker, "c", &message[..])?,
        [to("c", &[0x40, 0x02, 0x00, 0x03])]
    );
    Ok(())
}

#[test]
fn protocol_violations_never_reach_the_broker() -> TestResult {
    let mut broker = open_broker();
    connect(&mut broker, &hello(0x02, "c", &[]))?;
    // [MQTT-3.1.2-3] the reserved connect flag; [MQTT-3.1.0-2] a second
    // CONNECT; [MQTT-3.8.1-1] SUBSCRIBE with reserved flags 0000.
    assert!(connect(&mut broker, &hello(0x03, "d", &[])).is_err());
    assert!(send(&mut broker, "c", &hello(0x02, "c", &[])).is_err());
    assert!(
        send(
            &mut broker,
            "c",
            &[0x80, 0x06, 0x00, 0x01, 0x00, 0x01, b't', 0x00]
        )
        .is_err()
    );
    assert_eq!(broker.session_count(), 1);
    // The session is as it was.
    assert_eq!(
        send(&mut broker, "c", &[0xc0, 0x00])?,
        [to("c", &[0xd0, 0x00])]
    );
    Ok(())
}
