//! MQTT 3.1.1 clients on the async runtime, over real sockets. Compiled only
//! with `--features runtime`.
//!
//! The 3.1.1 side of every test speaks in bytes written out here from the
//! packet layouts of the OASIS Standard "MQTT Version 3.1.1" (29 October
//! 2014); nothing it sends or expects goes through the crate's own 3.1.1
//! encoder or decoder. Section numbers and `[MQTT-x.y.z-n]` conformance
//! statements refer to that document unless "5.0" is named. The MQTT 5.0
//! side of the mixed-version tests uses the crate's v5 codec.
#![cfg(feature = "runtime")]

use bytes::Bytes;
use cave_home_mqtt::broker::auth::{AclAction, Authenticator};
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::Server;
use cave_home_mqtt::runtime::frame::{read_packet, write_packet};
use cave_home_mqtt::runtime::tls::ring_provider;
use cave_home_mqtt::v5::packet::{
    ConnAckV5, ConnectV5, DisconnectV5, PacketV5, PubAckV5, PublishV5, RetainHandling, SubAckV5,
    SubscribeV5, SubscriptionV5,
};
use cave_home_mqtt::v5::property::Property;
use cave_home_mqtt::v5::reason::ReasonCode;
use futures_util::{SinkExt, StreamExt};
use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step; a broker that stops answering fails the
/// test instead of hanging it.
const WAIT: Duration = Duration::from_secs(10);

/// §3.1.2.3 Connect Flags.
const CLEAN_SESSION: u8 = 0x02;
const WILL: u8 = 0x04;
const WILL_QOS_1: u8 = 0x08;
const WILL_RETAIN: u8 = 0x20;
const PASSWORD: u8 = 0x40;
const USER_NAME: u8 = 0x80;

/// §3.2 CONNACK: no session present, return code 0 (accepted).
const CONNACK_ACCEPTED: [u8; 4] = [0x20, 0x02, 0x00, 0x00];
/// §3.12 PINGREQ and §3.13 PINGRESP.
const PINGREQ: [u8; 2] = [0xc0, 0x00];
const PINGRESP: [u8; 2] = [0xd0, 0x00];
/// §3.14 DISCONNECT.
const DISCONNECT: [u8; 2] = [0xe0, 0x00];

// ---- 3.1.1 bytes, from the specification ----------------------------------------

/// A control packet: first header byte, the Remaining Length in the
/// variable-length encoding of §2.2.3, then the body.
fn packet(first: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    let mut left = body.len();
    loop {
        let mut digit = u8::try_from(left % 128).unwrap_or(0);
        left /= 128;
        if left > 0 {
            digit |= 0x80;
        }
        out.push(digit);
        if left == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

/// §1.5.3 UTF-8 encoded string (and the length-prefixed binary fields of
/// §3.1.3): a two-byte big-endian length, then the bytes.
fn field(bytes: &[u8]) -> Vec<u8> {
    let mut out = u16::try_from(bytes.len())
        .unwrap_or(u16::MAX)
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(bytes);
    out
}

/// §3.1 CONNECT with any protocol name and level, keep alive 0. `rest` holds
/// the payload fields after the client identifier, in the order of §3.1.3.
fn connect_as(name: &str, level: u8, flags: u8, client_id: &str, rest: &[u8]) -> Vec<u8> {
    let mut body = field(name.as_bytes());
    body.extend_from_slice(&[level, flags, 0x00, 0x00]);
    body.extend(field(client_id.as_bytes()));
    body.extend_from_slice(rest);
    packet(0x10, &body)
}

/// §3.1 CONNECT for MQTT 3.1.1: protocol name "MQTT", level 4.
fn connect(flags: u8, client_id: &str, rest: &[u8]) -> Vec<u8> {
    connect_as("MQTT", 4, flags, client_id, rest)
}

/// §3.3 PUBLISH. `flags` are bits 3-0 of the first byte (DUP 0x08, `QoS`
/// 0x02 / 0x04, RETAIN 0x01); the packet identifier follows the topic name
/// only above `QoS` 0.
fn publish(flags: u8, topic: &str, packet_id: Option<u16>, payload: &[u8]) -> Vec<u8> {
    let mut body = field(topic.as_bytes());
    if let Some(id) = packet_id {
        body.extend_from_slice(&id.to_be_bytes());
    }
    body.extend_from_slice(payload);
    packet(0x30 | flags, &body)
}

/// §3.8 SUBSCRIBE: packet identifier, then topic filter / requested `QoS`
/// pairs. The reserved flags of the first byte are 0010.
fn subscribe(packet_id: u16, filters: &[(&str, u8)]) -> Vec<u8> {
    let mut body = packet_id.to_be_bytes().to_vec();
    for (filter, qos) in filters {
        body.extend(field(filter.as_bytes()));
        body.push(*qos);
    }
    packet(0x82, &body)
}

/// §3.10 UNSUBSCRIBE: packet identifier, then topic filters.
fn unsubscribe(packet_id: u16, filters: &[&str]) -> Vec<u8> {
    let mut body = packet_id.to_be_bytes().to_vec();
    for filter in filters {
        body.extend(field(filter.as_bytes()));
    }
    packet(0xa2, &body)
}

/// §3.4-§3.7 and §3.11: an acknowledgement is its first byte, Remaining
/// Length 2 and the packet identifier. PUBACK 0x40, PUBREC 0x50, PUBREL
/// 0x62, PUBCOMP 0x70, UNSUBACK 0xb0.
fn ack(first: u8, packet_id: u16) -> Vec<u8> {
    let [high, low] = packet_id.to_be_bytes();
    vec![first, 0x02, high, low]
}

// ---- sockets ----------------------------------------------------------------------

fn open_broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Broker::new(BrokerConfig::default(), auth)
}

async fn tcp_server(broker: Broker) -> io::Result<SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = Server::new(broker);
    tokio::spawn(async move {
        let _ = server.serve_tcp(listener).await;
    });
    Ok(addr)
}

async fn send<W: AsyncWrite + Unpin>(stream: &mut W, bytes: &[u8]) -> TestResult {
    stream.write_all(bytes).await?;
    Ok(())
}

/// One whole control packet as raw bytes, or `None` once the peer has closed
/// the connection.
async fn read_frame<R: AsyncRead + Unpin>(stream: &mut R) -> Result<Option<Vec<u8>>, TestError> {
    let mut frame = vec![0_u8];
    match stream.read_exact(&mut frame).await {
        Ok(_) => {}
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    }
    // §2.2.3: seven bits per byte, least significant group first.
    let mut remaining = 0_usize;
    let mut shift = 0_u32;
    loop {
        let digit = stream.read_u8().await?;
        frame.push(digit);
        remaining |= usize::from(digit & 0x7f) << shift;
        if digit & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 21 {
            return Err("Remaining Length of more than four bytes".into());
        }
    }
    let start = frame.len();
    frame.resize(start + remaining, 0);
    stream.read_exact(&mut frame[start..]).await?;
    Ok(Some(frame))
}

/// The next packet from the broker, or `None` once it has closed the
/// connection.
async fn next_frame<R: AsyncRead + Unpin>(stream: &mut R) -> Result<Option<Vec<u8>>, TestError> {
    timeout(WAIT, read_frame(stream)).await?
}

/// The broker's next packet must be exactly `expected`.
async fn expect<R: AsyncRead + Unpin>(stream: &mut R, expected: &[u8]) -> TestResult {
    let frame = next_frame(stream).await?;
    assert_eq!(frame.as_deref(), Some(expected));
    Ok(())
}

/// The broker must close the connection without sending anything more.
async fn expect_closed<R: AsyncRead + Unpin>(stream: &mut R) -> TestResult {
    assert_eq!(next_frame(stream).await?, None);
    Ok(())
}

/// PINGREQ must be answered next: nothing else was on its way to this client.
async fn expect_nothing_pending(stream: &mut TcpStream) -> TestResult {
    send(stream, &PINGREQ).await?;
    expect(stream, &PINGRESP).await
}

/// Open a connection, send the CONNECT `hello` and expect the CONNACK `reply`.
async fn connected(addr: SocketAddr, hello: &[u8], reply: &[u8]) -> Result<TcpStream, TestError> {
    let mut stream = TcpStream::connect(addr).await?;
    send(&mut stream, hello).await?;
    expect(&mut stream, reply).await?;
    Ok(stream)
}

/// A 3.1.1 client with a clean session.
async fn client(addr: SocketAddr, client_id: &str) -> Result<TcpStream, TestError> {
    connected(
        addr,
        &connect(CLEAN_SESSION, client_id, &[]),
        &CONNACK_ACCEPTED,
    )
    .await
}

/// A 3.1.1 client with a clean session and one granted subscription.
async fn subscriber(
    addr: SocketAddr,
    client_id: &str,
    filter: &str,
    qos: u8,
) -> Result<TcpStream, TestError> {
    let mut stream = client(addr, client_id).await?;
    send(&mut stream, &subscribe(1, &[(filter, qos)])).await?;
    expect(&mut stream, &[0x90, 0x03, 0x00, 0x01, qos]).await?;
    Ok(stream)
}

/// The packet identifier the broker chose for a PUBLISH above `QoS` 0: the
/// two bytes after the topic name (§3.3.2.2).
fn packet_id_of(frame: &[u8]) -> Result<u16, TestError> {
    // Skip the first byte and the Remaining Length (§2.2.3).
    let mut at = 1;
    while frame.get(at).is_some_and(|digit| digit & 0x80 != 0) {
        at += 1;
    }
    at += 1;
    let length = frame
        .get(at..at + 2)
        .ok_or("PUBLISH without a topic name")?;
    at += 2 + usize::from(u16::from_be_bytes([length[0], length[1]]));
    let id = frame
        .get(at..at + 2)
        .ok_or("PUBLISH without a packet identifier")?;
    let id = u16::from_be_bytes([id[0], id[1]]);
    assert_ne!(id, 0, "[MQTT-2.3.1-1] the packet identifier is non-zero");
    Ok(id)
}

// ---- §3.1 CONNECT / §3.2 CONNACK ------------------------------------------------------

#[tokio::test]
async fn connect_at_protocol_level_4_is_accepted() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut stream = TcpStream::connect(addr).await?;
    // §3.1, byte by byte.
    let connect = [
        0x10, 0x10, // CONNECT, Remaining Length 16
        0x00, 0x04, b'M', b'Q', b'T', b'T', // §3.1.2.1 protocol name
        0x04, // §3.1.2.2 protocol level 4
        0x02, // §3.1.2.3 connect flags: Clean Session
        0x00, 0x3c, // §3.1.2.10 keep alive 60 s
        0x00, 0x04, b'l', b'a', b'm', b'p', // §3.1.3.1 client identifier
    ];
    send(&mut stream, &connect).await?;
    // §3.2: flags 0 (Session Present 0), return code 0. [MQTT-3.1.4-4]
    expect(&mut stream, &[0x20, 0x02, 0x00, 0x00]).await?;
    // §3.12 / §3.13 [MQTT-3.12.4-1]
    send(&mut stream, &[0xc0, 0x00]).await?;
    expect(&mut stream, &[0xd0, 0x00]).await?;
    // §3.14: after DISCONNECT the broker closes the connection.
    send(&mut stream, &[0xe0, 0x00]).await?;
    expect_closed(&mut stream).await
}

#[tokio::test]
async fn unsupported_protocol_levels_get_return_code_1_and_are_closed() -> TestResult {
    // [MQTT-3.1.2-2]
    let addr = tcp_server(open_broker()).await?;
    for level in [0, 3, 6, 0x84, 0xff] {
        let hello = connect_as("MQTT", level, CLEAN_SESSION, "c", &[]);
        let mut stream = connected(addr, &hello, &[0x20, 0x02, 0x00, 0x01]).await?;
        expect_closed(&mut stream).await?;
    }
    // The listener keeps serving level 4.
    client(addr, "after").await?;
    Ok(())
}

#[tokio::test]
async fn level_5_is_served_next_to_level_4() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut legacy = client(addr, "v311").await?;
    // MQTT 5.0 §3.1 CONNECT: level 5, Clean Start, no properties; answered
    // with a 5.0 CONNACK: flags, Reason Code 0, and five bytes of
    // properties — Maximum Packet Size (0x27, 5.0 §3.2.2.3.6) 0x0080_0000,
    // the server's default of 8 MiB.
    let hello = [
        0x10, 0x0f, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x05, 0x02, 0x00, 0x00, 0x00, 0x00, 0x02,
        b'v', b'5',
    ];
    let connack = [0x20, 0x08, 0x00, 0x00, 0x05, 0x27, 0x00, 0x80, 0x00, 0x00];
    let mut modern = connected(addr, &hello, &connack).await?;
    expect_nothing_pending(&mut legacy).await?;
    expect_nothing_pending(&mut modern).await
}

#[tokio::test]
async fn other_protocol_names_are_closed_without_a_connack() -> TestResult {
    // [MQTT-3.1.2-1]: the broker speaks no protocol but "MQTT".
    let addr = tcp_server(open_broker()).await?;
    let hellos = [
        // MQTT 3.1 called itself "MQIsdp", level 3.
        connect_as("MQIsdp", 3, CLEAN_SESSION, "c", &[]),
        connect_as("mqtt", 4, CLEAN_SESSION, "c", &[]),
        connect_as("MQTTX", 4, CLEAN_SESSION, "c", &[]),
        connect_as("", 4, CLEAN_SESSION, "c", &[]),
    ];
    for hello in hellos {
        let mut stream = TcpStream::connect(addr).await?;
        send(&mut stream, &hello).await?;
        expect_closed(&mut stream).await?;
    }
    client(addr, "after").await?;
    Ok(())
}

#[tokio::test]
async fn connect_packets_that_break_section_3_1_are_closed_without_a_connack() -> TestResult {
    // [MQTT-3.1.4-1]
    let addr = tcp_server(open_broker()).await?;
    let will = [field(b"gone/c"), field(b"bye")].concat();
    let mut bad_fixed_header = connect(CLEAN_SESSION, "c", &[]);
    bad_fixed_header[0] = 0x11;
    let hellos = [
        // [MQTT-3.1.2-3] the reserved flag is set.
        connect(CLEAN_SESSION | 0x01, "c", &[]),
        // [MQTT-3.1.2-13] Will QoS without the Will Flag.
        connect(CLEAN_SESSION | WILL_QOS_1, "c", &[]),
        // [MQTT-3.1.2-15] Will Retain without the Will Flag.
        connect(CLEAN_SESSION | WILL_RETAIN, "c", &[]),
        // [MQTT-3.1.2-14] Will QoS 3.
        connect(CLEAN_SESSION | WILL | 0x18, "c", &will),
        // [MQTT-3.1.2-22] a password without a user name.
        connect(CLEAN_SESSION | PASSWORD, "c", &field(b"secret")),
        // [MQTT-3.1.2-9] the Will Flag without Will Topic and Will Message.
        connect(CLEAN_SESSION | WILL, "c", &[]),
        // [MQTT-3.1.2-19] the User Name Flag without a user name.
        connect(CLEAN_SESSION | USER_NAME, "c", &[]),
        // [MQTT-3.1.2-11] Will fields in the payload without the Will Flag.
        connect(CLEAN_SESSION, "c", &will),
        // [MQTT-4.7.1-1] a Will Topic with a wildcard is no Topic Name.
        connect(
            CLEAN_SESSION | WILL,
            "c",
            &[field(b"gone/#"), field(b"bye")].concat(),
        ),
        // [MQTT-3.1.3-4] a client identifier that is not UTF-8.
        packet(
            0x10,
            &[
                0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0x02, 0x00, 0x00, 0x00, 0x02, 0xc3, 0x28,
            ],
        ),
        // [MQTT-2.2.2-2] reserved bits of the fixed header.
        bad_fixed_header,
    ];
    for hello in hellos {
        let mut stream = TcpStream::connect(addr).await?;
        send(&mut stream, &hello).await?;
        expect_closed(&mut stream).await?;
    }
    client(addr, "after").await?;
    Ok(())
}

#[tokio::test]
async fn clean_session_0_stores_the_session_and_reports_it_present() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    // [MQTT-3.2.2-3] no stored session yet: Session Present 0.
    let mut durable = connected(addr, &connect(0, "durable", &[]), &CONNACK_ACCEPTED).await?;
    send(&mut durable, &subscribe(1, &[("home/#", 1)])).await?;
    expect(&mut durable, &[0x90, 0x03, 0x00, 0x01, 0x01]).await?;
    send(&mut durable, &DISCONNECT).await?;
    expect_closed(&mut durable).await?;

    // [MQTT-3.1.2-5] a QoS 1 message for the stored subscription is kept.
    let mut publisher = client(addr, "pub").await?;
    send(&mut publisher, &publish(0x02, "home/x", Some(9), b"queued")).await?;
    expect(&mut publisher, &ack(0x40, 9)).await?;

    // [MQTT-3.1.2-4] [MQTT-3.2.2-2] the session is resumed: Session Present 1.
    let mut durable =
        connected(addr, &connect(0, "durable", &[]), &[0x20, 0x02, 0x01, 0x00]).await?;
    let queued = next_frame(&mut durable).await?.ok_or("no queued PUBLISH")?;
    let id = packet_id_of(&queued)?;
    assert_eq!(queued, publish(0x02, "home/x", Some(id), b"queued"));
    send(&mut durable, &ack(0x40, id)).await?;
    // The subscription itself survived as well.
    send(&mut publisher, &publish(0x00, "home/y", None, b"live")).await?;
    expect(&mut durable, &publish(0x00, "home/y", None, b"live")).await
}

#[tokio::test]
async fn clean_session_1_discards_the_stored_session() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut durable = connected(addr, &connect(0, "c", &[]), &CONNACK_ACCEPTED).await?;
    send(&mut durable, &subscribe(1, &[("home/#", 1)])).await?;
    expect(&mut durable, &[0x90, 0x03, 0x00, 0x01, 0x01]).await?;
    send(&mut durable, &DISCONNECT).await?;
    expect_closed(&mut durable).await?;

    // [MQTT-3.2.2-1] Clean Session 1: Session Present 0 although a session
    // was stored.
    let mut clean = client(addr, "c").await?;
    send(&mut clean, &DISCONNECT).await?;
    expect_closed(&mut clean).await?;

    // [MQTT-3.1.2-6] nothing of either session is reused: no session is
    // present and the subscription is gone.
    let mut again = connected(addr, &connect(0, "c", &[]), &CONNACK_ACCEPTED).await?;
    let mut publisher = client(addr, "pub").await?;
    send(&mut publisher, &publish(0x02, "home/x", Some(3), b"lost")).await?;
    expect(&mut publisher, &ack(0x40, 3)).await?;
    expect_nothing_pending(&mut again).await
}

#[tokio::test]
async fn a_zero_length_client_identifier_needs_clean_session_1() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    // [MQTT-3.1.3-6] accepted with Clean Session 1; two such clients are
    // two different clients.
    let mut first = client(addr, "").await?;
    let mut second = client(addr, "").await?;
    expect_nothing_pending(&mut first).await?;
    expect_nothing_pending(&mut second).await?;
    // [MQTT-3.1.3-8] with Clean Session 0: return code 2, then closed.
    let mut refused = connected(addr, &connect(0, "", &[]), &[0x20, 0x02, 0x00, 0x02]).await?;
    expect_closed(&mut refused).await
}

#[tokio::test]
async fn credentials_are_checked_and_refused_with_return_code_4() -> TestResult {
    let mut auth = Authenticator::default();
    auth.set_default_allow(true);
    auth.add_user("anna", b"secret");
    let addr = tcp_server(Broker::new(BrokerConfig::default(), auth)).await?;
    let refused = [0x20, 0x02, 0x00, 0x04];
    let both = CLEAN_SESSION | USER_NAME | PASSWORD;
    let hellos = [
        // No credentials at all.
        connect(CLEAN_SESSION, "c", &[]),
        // §3.1.3.4 user name only.
        connect(CLEAN_SESSION | USER_NAME, "c", &field(b"anna")),
        // §3.1.3.5 the wrong password, and an unknown user.
        connect(both, "c", &[field(b"anna"), field(b"wrong")].concat()),
        connect(both, "c", &[field(b"eve"), field(b"secret")].concat()),
    ];
    for hello in hellos {
        // [MQTT-3.2.2-5] closed after a non-zero return code.
        let mut stream = connected(addr, &hello, &refused).await?;
        expect_closed(&mut stream).await?;
    }
    let hello = connect(both, "c", &[field(b"anna"), field(b"secret")].concat());
    let mut stream = connected(addr, &hello, &CONNACK_ACCEPTED).await?;
    expect_nothing_pending(&mut stream).await
}

#[tokio::test]
async fn a_second_connect_closes_the_connection() -> TestResult {
    // [MQTT-3.1.0-2]
    let addr = tcp_server(open_broker()).await?;
    let mut watcher = subscriber(addr, "watcher", "gone/+", 0).await?;
    let will = [field(b"gone/twice"), field(b"bye")].concat();
    let hello = connect(CLEAN_SESSION | WILL, "twice", &will);
    let mut stream = connected(addr, &hello, &CONNACK_ACCEPTED).await?;
    send(&mut stream, &hello).await?;
    expect_closed(&mut stream).await?;
    // §3.1.2.5: closed for a protocol error, so the Will is published.
    expect(&mut watcher, &publish(0x00, "gone/twice", None, b"bye")).await
}

// ---- §3.3 PUBLISH and its acknowledgements ------------------------------------------------

#[tokio::test]
async fn qos0_publish_reaches_a_subscriber() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut sub = client(addr, "sub").await?;
    // §3.8 SUBSCRIBE: packet identifier 1, "home/+/temp", requested QoS 0.
    let mut wire = vec![0x82, 0x10, 0x00, 0x01, 0x00, 0x0b];
    wire.extend_from_slice(b"home/+/temp");
    wire.push(0x00);
    send(&mut sub, &wire).await?;
    // §3.9 SUBACK: packet identifier 1, return code 0x00.
    expect(&mut sub, &[0x90, 0x03, 0x00, 0x01, 0x00]).await?;

    let mut publisher = client(addr, "pub").await?;
    // §3.3 PUBLISH at QoS 0: topic name, no packet identifier, payload.
    let mut wire = vec![0x30, 0x14, 0x00, 0x0e];
    wire.extend_from_slice(b"home/loft/temp");
    wire.extend_from_slice(b"21.5");
    send(&mut publisher, &wire).await?;
    // The subscriber gets the same bytes: no property block, RETAIN 0.
    expect(&mut sub, &wire).await?;
    // No acknowledgement at QoS 0 (Table 3.4).
    expect_nothing_pending(&mut publisher).await
}

#[tokio::test]
async fn qos1_publish_is_acknowledged_in_both_directions() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut sub = subscriber(addr, "sub", "door", 1).await?;
    let mut publisher = client(addr, "pub").await?;
    // PUBLISH at QoS 1, packet identifier 0x1234.
    send(
        &mut publisher,
        &[
            0x32, 0x0c, 0x00, 0x04, b'd', b'o', b'o', b'r', 0x12, 0x34, b'o', b'p', b'e', b'n',
        ],
    )
    .await?;
    // §3.4 PUBACK: the packet identifier and nothing else. [MQTT-4.3.2-2]
    expect(&mut publisher, &[0x40, 0x02, 0x12, 0x34]).await?;

    // The broker's own PUBLISH at QoS 1 carries its own packet identifier
    // and DUP 0. [MQTT-4.3.2-1]
    let delivery = next_frame(&mut sub).await?.ok_or("no PUBLISH")?;
    let id = packet_id_of(&delivery)?;
    assert_eq!(delivery, publish(0x02, "door", Some(id), b"open"));
    send(&mut sub, &ack(0x40, id)).await?;
    expect_nothing_pending(&mut sub).await
}

#[tokio::test]
async fn qos2_publish_completes_both_handshakes() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut sub = subscriber(addr, "sub", "door", 2).await?;
    let mut publisher = client(addr, "pub").await?;
    // PUBLISH at QoS 2, packet identifier 7.
    send(&mut publisher, &publish(0x04, "door", Some(7), b"open")).await?;
    // §3.5 PUBREC. [MQTT-4.3.3-2]
    expect(&mut publisher, &[0x50, 0x02, 0x00, 0x07]).await?;
    // A re-delivery (DUP 1) before PUBREL is acknowledged again but not
    // forwarded a second time.
    send(&mut publisher, &publish(0x0c, "door", Some(7), b"open")).await?;
    expect(&mut publisher, &[0x50, 0x02, 0x00, 0x07]).await?;
    // §3.6 PUBREL (reserved flags 0010) is answered with §3.7 PUBCOMP.
    send(&mut publisher, &[0x62, 0x02, 0x00, 0x07]).await?;
    expect(&mut publisher, &[0x70, 0x02, 0x00, 0x07]).await?;

    // Broker to subscriber: PUBLISH QoS 2, PUBREC, PUBREL, PUBCOMP.
    let delivery = next_frame(&mut sub).await?.ok_or("no PUBLISH")?;
    let id = packet_id_of(&delivery)?;
    assert_eq!(delivery, publish(0x04, "door", Some(id), b"open"));
    send(&mut sub, &ack(0x50, id)).await?;
    expect(&mut sub, &ack(0x62, id)).await?;
    send(&mut sub, &ack(0x70, id)).await?;
    // Exactly once.
    expect_nothing_pending(&mut sub).await
}

#[tokio::test]
async fn delivery_qos_is_the_lower_of_published_and_granted() -> TestResult {
    // [MQTT-3.8.4-6]
    let addr = tcp_server(open_broker()).await?;
    let mut at_most_once = subscriber(addr, "s0", "t", 0).await?;
    let mut at_least_once = subscriber(addr, "s1", "t", 1).await?;
    let mut publisher = client(addr, "pub").await?;
    send(&mut publisher, &publish(0x04, "t", Some(1), b"x")).await?;
    expect(&mut publisher, &ack(0x50, 1)).await?;
    expect(&mut at_most_once, &publish(0x00, "t", None, b"x")).await?;
    let delivery = next_frame(&mut at_least_once).await?.ok_or("no PUBLISH")?;
    let id = packet_id_of(&delivery)?;
    assert_eq!(delivery, publish(0x02, "t", Some(id), b"x"));
    Ok(())
}

#[tokio::test]
async fn the_dup_flag_of_a_publisher_is_not_forwarded() -> TestResult {
    // [MQTT-3.3.1-3]
    let addr = tcp_server(open_broker()).await?;
    let mut sub = subscriber(addr, "sub", "t", 1).await?;
    let mut publisher = client(addr, "pub").await?;
    send(&mut publisher, &publish(0x0a, "t", Some(5), b"again")).await?;
    expect(&mut publisher, &ack(0x40, 5)).await?;
    let delivery = next_frame(&mut sub).await?.ok_or("no PUBLISH")?;
    assert_eq!(delivery.first(), Some(&0x32), "QoS 1, DUP 0, RETAIN 0");
    Ok(())
}

#[tokio::test]
async fn retained_messages_are_stored_delivered_and_cleared() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut live = subscriber(addr, "live", "state/#", 0).await?;
    let mut publisher = client(addr, "pub").await?;
    // PUBLISH with RETAIN 1.
    let retained = [
        0x31, 0x0c, 0x00, 0x09, b's', b't', b'a', b't', b'e', b'/', b'f', b'a', b'n', b'1',
    ];
    send(&mut publisher, &retained).await?;
    // [MQTT-3.3.1-9] an established subscription sees RETAIN 0.
    expect(&mut live, &publish(0x00, "state/fan", None, b"1")).await?;
    expect_nothing_pending(&mut publisher).await?;

    // [MQTT-3.3.1-6] [MQTT-3.3.1-8] a new subscription gets it with RETAIN 1,
    // after the SUBACK.
    let mut late = client(addr, "late").await?;
    send(&mut late, &subscribe(2, &[("state/+", 1)])).await?;
    expect(&mut late, &[0x90, 0x03, 0x00, 0x02, 0x01]).await?;
    expect(&mut late, &publish(0x01, "state/fan", None, b"1")).await?;

    // [MQTT-3.3.1-10] [MQTT-3.3.1-11] a zero-length retained payload is
    // forwarded and removes the stored message.
    send(&mut publisher, &publish(0x01, "state/fan", None, b"")).await?;
    expect(&mut live, &publish(0x00, "state/fan", None, b"")).await?;
    expect_nothing_pending(&mut publisher).await?;
    let mut later = subscriber(addr, "later", "state/#", 0).await?;
    expect_nothing_pending(&mut later).await
}

#[tokio::test]
async fn an_unauthorized_publish_is_acknowledged_like_any_other() -> TestResult {
    // [MQTT-3.3.5-2]: 3.1.1 has no negative acknowledgement.
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.allow_any(AclAction::Publish, "open/#");
    let addr = tcp_server(Broker::new(BrokerConfig::default(), auth)).await?;
    let mut publisher = client(addr, "pub").await?;
    send(&mut publisher, &publish(0x02, "locked/x", Some(7), b"no")).await?;
    expect(&mut publisher, &[0x40, 0x02, 0x00, 0x07]).await?;
    send(&mut publisher, &publish(0x04, "locked/x", Some(8), b"no")).await?;
    expect(&mut publisher, &[0x50, 0x02, 0x00, 0x08]).await?;
    send(&mut publisher, &ack(0x62, 8)).await?;
    expect(&mut publisher, &[0x70, 0x02, 0x00, 0x08]).await
}

// ---- §3.1.2.5 Will ------------------------------------------------------------------------

#[tokio::test]
async fn the_will_is_published_when_the_connection_is_lost() -> TestResult {
    // [MQTT-3.1.2-8]
    let addr = tcp_server(open_broker()).await?;
    let mut watcher = subscriber(addr, "watcher", "status/+", 1).await?;
    // Connect Flags: Clean Session, Will Flag, Will QoS 1, Will Retain.
    let hello = [
        0x10, 0x26, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0x2e, 0x00, 0x00, // header
        0x00, 0x04, b'p', b'l', b'u', b'g', // client identifier
        0x00, 0x0b, b's', b't', b'a', b't', b'u', b's', b'/', b'p', b'l', b'u',
        b'g', // Will Topic
        0x00, 0x07, b'o', b'f', b'f', b'l', b'i', b'n', b'e', // Will Message
    ];
    let plug = connected(addr, &hello, &CONNACK_ACCEPTED).await?;
    drop(plug);
    let delivery = next_frame(&mut watcher).await?.ok_or("no Will")?;
    let id = packet_id_of(&delivery)?;
    assert_eq!(delivery, publish(0x02, "status/plug", Some(id), b"offline"));
    // [MQTT-3.1.2-17] published as a retained message.
    let mut late = client(addr, "late").await?;
    send(&mut late, &subscribe(1, &[("status/plug", 0)])).await?;
    expect(&mut late, &[0x90, 0x03, 0x00, 0x01, 0x00]).await?;
    expect(&mut late, &publish(0x01, "status/plug", None, b"offline")).await
}

#[tokio::test]
async fn disconnect_discards_the_will() -> TestResult {
    // [MQTT-3.14.4-3]
    let addr = tcp_server(open_broker()).await?;
    let mut watcher = subscriber(addr, "watcher", "status/+", 0).await?;
    let will = [field(b"status/plug"), field(b"offline")].concat();
    let hello = connect(CLEAN_SESSION | WILL, "plug", &will);
    let mut plug = connected(addr, &hello, &CONNACK_ACCEPTED).await?;
    send(&mut plug, &DISCONNECT).await?;
    expect_closed(&mut plug).await?;
    expect_nothing_pending(&mut watcher).await
}

// ---- §3.8-§3.11 SUBSCRIBE / UNSUBSCRIBE -----------------------------------------------------

#[tokio::test]
async fn suback_carries_one_return_code_per_filter_in_order() -> TestResult {
    // §3.9.3: 0x00, 0x01, 0x02 = granted QoS, 0x80 = failure. [MQTT-3.9.3-1]
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.allow_any(AclAction::Subscribe, "open/#");
    auth.allow_any(AclAction::Publish, "open/#");
    let addr = tcp_server(Broker::new(BrokerConfig::default(), auth)).await?;
    let mut sub = client(addr, "sub").await?;
    let filters = [("open/a", 0), ("locked/a", 1), ("open/b", 2), ("open/c", 1)];
    send(&mut sub, &subscribe(0x0a0b, &filters)).await?;
    expect(&mut sub, &[0x90, 0x06, 0x0a, 0x0b, 0x00, 0x80, 0x02, 0x01]).await?;
    // The granted subscriptions work.
    let mut publisher = client(addr, "pub").await?;
    send(&mut publisher, &publish(0x00, "open/b", None, b"x")).await?;
    expect(&mut sub, &publish(0x00, "open/b", None, b"x")).await
}

#[tokio::test]
async fn unsubscribe_is_acknowledged_and_stops_delivery() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut sub = subscriber(addr, "sub", "a/#", 0).await?;
    // §3.10 UNSUBSCRIBE, packet identifier 0x0102, one filter "a/#".
    send(
        &mut sub,
        &[0xa2, 0x07, 0x01, 0x02, 0x00, 0x03, b'a', b'/', b'#'],
    )
    .await?;
    // §3.11 UNSUBACK. [MQTT-3.10.4-4]
    expect(&mut sub, &[0xb0, 0x02, 0x01, 0x02]).await?;
    // [MQTT-3.10.4-5] also when no subscription is deleted.
    send(&mut sub, &unsubscribe(3, &["nothing/here", "a/#"])).await?;
    expect(&mut sub, &[0xb0, 0x02, 0x00, 0x03]).await?;

    let mut publisher = client(addr, "pub").await?;
    send(&mut publisher, &publish(0x02, "a/b", Some(1), b"x")).await?;
    expect(&mut publisher, &ack(0x40, 1)).await?;
    expect_nothing_pending(&mut sub).await
}

// ---- protocol violations ----------------------------------------------------------------------

/// Packets after which the broker must close the Network Connection.
fn violations() -> Vec<Vec<u8>> {
    vec![
        // [MQTT-3.8.1-1] [MQTT-3.10.1-1] [MQTT-3.6.1-1] reserved flags that
        // must be 0010.
        vec![0x80, 0x06, 0x00, 0x01, 0x00, 0x01, b't', 0x00],
        vec![0xa0, 0x05, 0x00, 0x01, 0x00, 0x01, b't'],
        vec![0x60, 0x02, 0x00, 0x01],
        // [MQTT-2.2.2-2] [MQTT-3.14.1-1] reserved flags that must be 0000.
        vec![0x41, 0x02, 0x00, 0x01],
        vec![0x52, 0x02, 0x00, 0x01],
        vec![0x78, 0x02, 0x00, 0x01],
        vec![0xc8, 0x00],
        vec![0xe1, 0x00],
        // [MQTT-3.3.1-4] both QoS bits; [MQTT-3.3.1-2] DUP at QoS 0.
        publish(0x06, "t", Some(1), b"x"),
        publish(0x08, "t", None, b"x"),
        // [MQTT-3.3.2-2] wildcards in a Topic Name; [MQTT-4.7.3-1] no
        // character at all; [MQTT-1.5.3-2] U+0000; [MQTT-1.5.3-1] ill-formed
        // UTF-8 and a surrogate.
        publish(0x00, "a/+", None, b"x"),
        publish(0x00, "#", None, b"x"),
        publish(0x00, "", None, b"x"),
        publish(0x00, "a\0b", None, b"x"),
        vec![0x30, 0x04, 0x00, 0x02, 0xc3, 0x28],
        vec![0x30, 0x05, 0x00, 0x03, 0xed, 0xa0, 0x80],
        // [MQTT-2.3.1-1] packet identifier 0.
        publish(0x02, "t", Some(0), b"x"),
        subscribe(0, &[("t", 0)]),
        unsubscribe(0, &["t"]),
        // [MQTT-3.8.3-3] [MQTT-3.10.3-2] no topic filter.
        vec![0x82, 0x02, 0x00, 0x01],
        vec![0xa2, 0x02, 0x00, 0x01],
        // [MQTT-3-8.3-4] requested QoS 3, and a reserved bit.
        subscribe(1, &[("t", 3)]),
        subscribe(1, &[("t", 0x81)]),
        // [MQTT-4.7.1-2] [MQTT-4.7.1-3] misplaced wildcards.
        subscribe(1, &[("a/#/b", 0)]),
        subscribe(1, &[("a+", 0)]),
        unsubscribe(1, &["a#"]),
        // Packets only a server sends (§2.2.1 Table 2.1).
        CONNACK_ACCEPTED.to_vec(),
        vec![0x90, 0x03, 0x00, 0x01, 0x00],
        vec![0xb0, 0x02, 0x00, 0x01],
        PINGRESP.to_vec(),
        // Reserved packet types 0 and 15.
        vec![0x00, 0x00],
        vec![0xf0, 0x00],
        // §3.4-§3.7, §3.12, §3.14: a body these packets do not have. The
        // first is a well-formed MQTT 5.0 PUBACK with a Reason Code.
        vec![0x40, 0x03, 0x00, 0x01, 0x00],
        vec![0x62, 0x04, 0x00, 0x01, 0x00, 0x00],
        vec![0xc0, 0x01, 0x00],
        vec![0xe0, 0x02, 0x00, 0x00],
        // §2.2.3 a Remaining Length that does not end with its fourth byte.
        vec![0x30, 0xff, 0xff, 0xff, 0xff],
    ]
}

#[tokio::test]
async fn protocol_violations_close_only_the_offending_connection() -> TestResult {
    // [MQTT-4.8.0-1]
    let addr = tcp_server(open_broker()).await?;
    let mut bystander = subscriber(addr, "bystander", "gone/+", 0).await?;
    for (index, bytes) in violations().iter().enumerate() {
        let name = format!("bad{index}");
        let topic = format!("gone/{name}");
        let will = [field(topic.as_bytes()), field(b"bye")].concat();
        let hello = connect(CLEAN_SESSION | WILL, &name, &will);
        let mut offender = connected(addr, &hello, &CONNACK_ACCEPTED).await?;
        send(&mut offender, bytes).await?;
        assert_eq!(next_frame(&mut offender).await?, None, "{bytes:02x?}");
        // §3.1.2.5: the offender's Will is published, and the bystander's
        // session goes on.
        let will = next_frame(&mut bystander).await?;
        assert_eq!(
            will,
            Some(publish(0x00, &topic, None, b"bye")),
            "{bytes:02x?}"
        );
    }
    expect_nothing_pending(&mut bystander).await
}

#[tokio::test]
async fn the_first_packet_must_be_connect() -> TestResult {
    // [MQTT-3.1.0-1]
    let addr = tcp_server(open_broker()).await?;
    let openers = [
        PINGREQ.to_vec(),
        subscribe(1, &[("t", 0)]),
        publish(0x00, "t", None, b"x"),
        DISCONNECT.to_vec(),
    ];
    for opener in openers {
        let mut stream = TcpStream::connect(addr).await?;
        send(&mut stream, &opener).await?;
        expect_closed(&mut stream).await?;
    }
    client(addr, "after").await?;
    Ok(())
}

// ---- MQTT 3.1.1 next to MQTT 5.0 ------------------------------------------------------------

async fn v5_packet<R: AsyncRead + Unpin>(stream: &mut R) -> Result<PacketV5, TestError> {
    Ok(timeout(WAIT, read_packet(stream))
        .await??
        .ok_or("the broker closed the connection")?)
}

async fn v5_client(addr: SocketAddr, client_id: &str) -> Result<TcpStream, TestError> {
    let mut stream = TcpStream::connect(addr).await?;
    let connect = ConnectV5 {
        client_id: client_id.to_owned(),
        clean_start: true,
        keep_alive_secs: 0,
        properties: vec![],
        will: None,
        username: None,
        password: None,
    };
    write_packet(&mut stream, &PacketV5::Connect(connect)).await?;
    // 5.0 §3.2.2.3.6: the server's maximum packet size, 8 MiB by default.
    let accepted = PacketV5::ConnAck(ConnAckV5 {
        session_present: false,
        reason_code: ReasonCode::Success,
        properties: vec![Property::MaximumPacketSize(8 * 1024 * 1024)],
    });
    assert_eq!(v5_packet(&mut stream).await?, accepted);
    Ok(stream)
}

fn v5_publish(
    topic: &str,
    qos: QoS,
    packet_id: Option<u16>,
    properties: Vec<Property>,
) -> PacketV5 {
    PacketV5::Publish(PublishV5 {
        topic: topic.to_owned(),
        qos,
        retain: false,
        dup: false,
        packet_id,
        properties,
        payload: Bytes::from_static(b"21.5"),
    })
}

#[tokio::test]
async fn a_v5_publish_reaches_a_v311_subscriber_without_its_properties() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut sub = subscriber(addr, "legacy", "home/#", 1).await?;
    let mut publisher = v5_client(addr, "modern").await?;
    let properties = vec![
        Property::PayloadFormatIndicator(1),
        Property::MessageExpiryInterval(60),
        Property::ContentType("text/plain".to_owned()),
        Property::ResponseTopic("reply/here".to_owned()),
        Property::CorrelationData(Bytes::from_static(b"\x01\x02")),
        Property::UserProperty("unit".to_owned(), "celsius".to_owned()),
    ];
    let message = v5_publish("home/temp", QoS::AtLeastOnce, Some(7), properties);
    write_packet(&mut publisher, &message).await?;
    let acknowledged = PacketV5::PubAck(PubAckV5 {
        packet_id: 7,
        reason_code: ReasonCode::Success,
        properties: vec![],
    });
    assert_eq!(v5_packet(&mut publisher).await?, acknowledged);

    // 3.1.1 §3.3: topic name, packet identifier, payload. No property
    // length, no properties.
    let delivery = next_frame(&mut sub).await?.ok_or("no PUBLISH")?;
    let id = packet_id_of(&delivery)?;
    let [high, low] = id.to_be_bytes();
    let mut expected = vec![0x32, 0x11, 0x00, 0x09];
    expected.extend_from_slice(b"home/temp");
    expected.extend_from_slice(&[high, low]);
    expected.extend_from_slice(b"21.5");
    assert_eq!(delivery, expected);
    send(&mut sub, &ack(0x40, id)).await?;
    expect_nothing_pending(&mut sub).await
}

#[tokio::test]
async fn a_v5_topic_alias_never_reaches_a_v311_subscriber() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut sub = subscriber(addr, "legacy", "home/#", 0).await?;
    let mut publisher = v5_client(addr, "modern").await?;
    // Topic name and alias together: delivered under the topic name.
    let aliased = v5_publish(
        "home/temp",
        QoS::AtMostOnce,
        None,
        vec![Property::TopicAlias(1)],
    );
    write_packet(&mut publisher, &aliased).await?;
    expect(&mut sub, &publish(0x00, "home/temp", None, b"21.5")).await?;
    // The alias alone (5.0 §3.3.2.3.4). Whatever the broker answers its
    // publisher, a 3.1.1 subscriber is never sent a PUBLISH without a topic
    // name and stays connected: up to the marker it sees nothing but the
    // message under its full topic name.
    let alias_only = v5_publish("", QoS::AtLeastOnce, Some(2), vec![Property::TopicAlias(1)]);
    write_packet(&mut publisher, &alias_only).await?;
    let _answer = timeout(WAIT, read_packet(&mut publisher)).await?;
    let mut marker = client(addr, "marker").await?;
    send(&mut marker, &publish(0x00, "home/marker", None, b"end")).await?;
    loop {
        let frame = next_frame(&mut sub)
            .await?
            .ok_or("the subscriber was closed")?;
        if frame == publish(0x00, "home/marker", None, b"end") {
            return Ok(());
        }
        assert_eq!(frame, publish(0x00, "home/temp", None, b"21.5"));
    }
}

#[tokio::test]
async fn a_v311_publish_reaches_a_v5_subscriber() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut sub = v5_client(addr, "modern").await?;
    let request = SubscribeV5 {
        packet_id: 1,
        properties: vec![],
        subscriptions: vec![SubscriptionV5 {
            topic_filter: "home/#".to_owned(),
            qos: QoS::AtLeastOnce,
            no_local: false,
            retain_as_published: false,
            retain_handling: RetainHandling::SendOnSubscribe,
        }],
    };
    write_packet(&mut sub, &PacketV5::Subscribe(request)).await?;
    let granted = PacketV5::SubAck(SubAckV5 {
        packet_id: 1,
        properties: vec![],
        reason_codes: vec![ReasonCode::GrantedQoS1],
    });
    assert_eq!(v5_packet(&mut sub).await?, granted);

    let mut publisher = client(addr, "legacy").await?;
    send(
        &mut publisher,
        &publish(0x02, "home/temp", Some(3), b"21.5"),
    )
    .await?;
    expect(&mut publisher, &ack(0x40, 3)).await?;
    // A 5.0 PUBLISH with an empty property block, under the broker's own
    // packet identifier.
    let delivery = v5_packet(&mut sub).await?;
    let id = match &delivery {
        PacketV5::Publish(publish) => publish.packet_id,
        other => return Err(format!("expected PUBLISH, got {other:?}").into()),
    };
    assert!(id.is_some_and(|id| id != 0));
    assert_eq!(
        delivery,
        v5_publish("home/temp", QoS::AtLeastOnce, id, vec![])
    );
    Ok(())
}

#[tokio::test]
async fn a_session_is_taken_over_across_protocol_versions() -> TestResult {
    // [MQTT-3.1.4-2]: 3.1.1 has no server-sent DISCONNECT, so the existing
    // 3.1.1 client is closed without a packet.
    let addr = tcp_server(open_broker()).await?;
    let mut legacy = client(addr, "dup").await?;
    let mut modern = v5_client(addr, "dup").await?;
    expect_closed(&mut legacy).await?;
    // And the other way round: the existing 5.0 client is sent DISCONNECT
    // with Reason Code 0x8E (Session taken over), then closed (5.0
    // [MQTT-3.1.4-3]).
    let mut legacy = client(addr, "dup").await?;
    let taken_over = PacketV5::Disconnect(DisconnectV5 {
        reason_code: ReasonCode::SessionTakenOver,
        properties: vec![],
    });
    assert_eq!(v5_packet(&mut modern).await?, taken_over);
    assert_eq!(timeout(WAIT, read_packet(&mut modern)).await??, None);
    expect_nothing_pending(&mut legacy).await
}

#[tokio::test]
async fn a_takeover_ends_a_session_that_was_started_with_clean_session_1() -> TestResult {
    let addr = tcp_server(open_broker()).await?;
    let mut watcher = subscriber(addr, "watcher", "gone/#", 0).await?;
    // Clean Session 1 and a Will: Will Topic "gone/lamp", Will Message
    // "first". The session subscribes to "to/lamp".
    let will = [field(b"gone/lamp"), field(b"first")].concat();
    let hello = connect(CLEAN_SESSION | WILL, "lamp", &will);
    let mut old = connected(addr, &hello, &CONNACK_ACCEPTED).await?;
    send(&mut old, &subscribe(1, &[("to/lamp", 0)])).await?;
    expect(&mut old, &[0x90, 0x03, 0x00, 0x01, 0x00]).await?;

    // [MQTT-3.1.2-6]: "This Session lasts as long as the Network
    // Connection. State data associated with this Session MUST NOT be
    // reused in any subsequent Session". A second connection with Clean
    // Session 0 finds nothing stored: Session Present 0 ([MQTT-3.2.2-3]).
    let mut new = connected(addr, &connect(0, "lamp", &[]), &CONNACK_ACCEPTED).await?;
    // [MQTT-3.1.4-2]: the existing client is disconnected, and
    // [MQTT-3.1.2-8]: its Will is published.
    expect_closed(&mut old).await?;
    expect(&mut watcher, &publish(0x00, "gone/lamp", None, b"first")).await?;

    // The subscription is not reused: a message for "to/lamp" is
    // acknowledged and does not reach the new connection.
    let mut publisher = client(addr, "pub").await?;
    send(&mut publisher, &publish(0x02, "to/lamp", Some(3), b"on")).await?;
    expect(&mut publisher, &ack(0x40, 3)).await?;
    expect_nothing_pending(&mut new).await?;
    // The Will was published once.
    expect_nothing_pending(&mut watcher).await
}

// ---- the other listeners ------------------------------------------------------------------------

#[tokio::test]
async fn tls_serves_v311_clients() -> TestResult {
    use tokio_rustls::TlsConnector;
    use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
    use tokio_rustls::rustls::{ClientConfig, RootCertStore};

    let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
    let acceptor = cave_home_mqtt::runtime::tls::acceptor_from_pem(
        &cert.cert.pem(),
        &cert.signing_key.serialize_pem(),
    )?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = Server::new(open_broker());
    tokio::spawn(async move {
        let _ = server.serve_tls(listener, acceptor).await;
    });

    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(cert.cert.der().to_vec()))?;
    let config = ClientConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));
    let tcp = TcpStream::connect(addr).await?;
    let mut tls = connector
        .connect(ServerName::try_from("localhost")?, tcp)
        .await?;

    send(&mut tls, &connect(CLEAN_SESSION, "tls", &[])).await?;
    expect(&mut tls, &CONNACK_ACCEPTED).await?;
    send(&mut tls, &subscribe(1, &[("t", 0)])).await?;
    expect(&mut tls, &[0x90, 0x03, 0x00, 0x01, 0x00]).await?;
    send(&mut tls, &publish(0x00, "t", None, b"echo")).await?;
    expect(&mut tls, &publish(0x00, "t", None, b"echo")).await
}

type Ws = WebSocketStream<TcpStream>;

/// A TCP listener and a WebSocket listener on the same broker.
async fn tcp_and_ws_servers() -> io::Result<(SocketAddr, SocketAddr)> {
    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let ws = TcpListener::bind("127.0.0.1:0").await?;
    let addrs = (tcp.local_addr()?, ws.local_addr()?);
    let server = Arc::new(Server::new(open_broker()));
    let other = server.clone();
    tokio::spawn(async move {
        let _ = server.serve_tcp(tcp).await;
    });
    tokio::spawn(async move {
        let _ = other.serve_ws(ws).await;
    });
    Ok(addrs)
}

async fn ws_client(addr: SocketAddr) -> Result<Ws, TestError> {
    let tcp = TcpStream::connect(addr).await?;
    let (ws, _response) = tokio_tungstenite::client_async(format!("ws://{addr}/mqtt"), tcp).await?;
    Ok(ws)
}

/// The next binary message, or `None` for a Close frame.
async fn ws_next(ws: &mut Ws) -> Result<Option<Vec<u8>>, TestError> {
    match timeout(WAIT, ws.next()).await? {
        Some(Ok(Message::Binary(bytes))) => Ok(Some(bytes.to_vec())),
        Some(Ok(Message::Close(_))) => Ok(None),
        Some(Ok(other)) => Err(format!("unexpected message {other:?}").into()),
        Some(Err(error)) => Err(error.into()),
        None => Err("the WebSocket ended without a Close frame".into()),
    }
}

#[tokio::test]
async fn websocket_serves_v311_clients() -> TestResult {
    let (tcp_addr, ws_addr) = tcp_and_ws_servers().await?;
    let mut ws = ws_client(ws_addr).await?;
    // [MQTT-6.0.0-2] packets need not be aligned with messages: CONNECT and
    // the start of a SUBSCRIBE, then its rest and a PINGREQ.
    let hello = connect(CLEAN_SESSION, "ws", &[]);
    let request = subscribe(1, &[("ws/#", 0)]);
    let (head, tail) = request.split_at(4);
    ws.send(Message::Binary([hello.as_slice(), head].concat().into()))
        .await?;
    ws.send(Message::Binary([tail, PINGREQ.as_slice()].concat().into()))
        .await?;
    // Each answer is one binary message holding one packet.
    assert_eq!(ws_next(&mut ws).await?, Some(CONNACK_ACCEPTED.to_vec()));
    assert_eq!(
        ws_next(&mut ws).await?,
        Some(vec![0x90, 0x03, 0x00, 0x01, 0x00])
    );
    assert_eq!(ws_next(&mut ws).await?, Some(PINGRESP.to_vec()));

    // Both ways between a WebSocket client and a TCP client.
    let mut tcp = subscriber(tcp_addr, "tcp", "tcp/#", 0).await?;
    send(&mut tcp, &publish(0x00, "ws/in", None, b"to ws")).await?;
    assert_eq!(
        ws_next(&mut ws).await?,
        Some(publish(0x00, "ws/in", None, b"to ws"))
    );
    ws.send(Message::Binary(
        publish(0x00, "tcp/in", None, b"to tcp").into(),
    ))
    .await?;
    expect(&mut tcp, &publish(0x00, "tcp/in", None, b"to tcp")).await
}

#[tokio::test]
async fn websocket_refuses_and_closes_like_tcp() -> TestResult {
    let (_tcp_addr, ws_addr) = tcp_and_ws_servers().await?;
    // [MQTT-3.1.2-2] an unsupported level: return code 1, then Close.
    let mut ws = ws_client(ws_addr).await?;
    let hello = connect_as("MQTT", 3, CLEAN_SESSION, "c", &[]);
    ws.send(Message::Binary(hello.into())).await?;
    assert_eq!(ws_next(&mut ws).await?, Some(vec![0x20, 0x02, 0x00, 0x01]));
    assert_eq!(ws_next(&mut ws).await?, None);
    // [MQTT-3.1.3-8] no client identifier with Clean Session 0.
    let mut ws = ws_client(ws_addr).await?;
    ws.send(Message::Binary(connect(0, "", &[]).into())).await?;
    assert_eq!(ws_next(&mut ws).await?, Some(vec![0x20, 0x02, 0x00, 0x02]));
    assert_eq!(ws_next(&mut ws).await?, None);
    // [MQTT-4.8.0-1] a protocol violation after CONNECT: SUBSCRIBE with
    // reserved flags 0000.
    let mut ws = ws_client(ws_addr).await?;
    ws.send(Message::Binary(connect(CLEAN_SESSION, "c", &[]).into()))
        .await?;
    assert_eq!(ws_next(&mut ws).await?, Some(CONNACK_ACCEPTED.to_vec()));
    let bad = vec![0x80, 0x06, 0x00, 0x01, 0x00, 0x01, b't', 0x00];
    ws.send(Message::Binary(bad.into())).await?;
    assert_eq!(ws_next(&mut ws).await?, None);
    Ok(())
}

#[tokio::test]
async fn websocket_closes_a_v311_client_that_sends_a_text_frame() -> TestResult {
    // [MQTT-6.0.0-1]
    let (_tcp_addr, ws_addr) = tcp_and_ws_servers().await?;
    // A well-formed PUBLISH whose bytes happen to be valid UTF-8.
    let text = String::from_utf8(publish(0x00, "t", None, b"x"))?;
    let mut ws = ws_client(ws_addr).await?;
    ws.send(Message::Binary(connect(CLEAN_SESSION, "c", &[]).into()))
        .await?;
    assert_eq!(ws_next(&mut ws).await?, Some(CONNACK_ACCEPTED.to_vec()));
    ws.send(Message::Text(text.into())).await?;
    assert_eq!(ws_next(&mut ws).await?, None);
    // The CONNECT itself in a text frame.
    let hello = String::from_utf8(connect(CLEAN_SESSION, "c", &[]))?;
    let mut ws = ws_client(ws_addr).await?;
    ws.send(Message::Text(hello.into())).await?;
    assert_eq!(ws_next(&mut ws).await?, None);
    Ok(())
}
