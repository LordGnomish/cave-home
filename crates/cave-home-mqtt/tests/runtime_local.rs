// SPDX-License-Identifier: Apache-2.0
//! A client inside the process of the server, next to devices on the
//! network. Compiled only with `--features runtime`.
//!
//! The home uses it to hear what its devices publish and to send them
//! commands: without a network connection to itself, without a sign-in, and
//! without opening the server to anybody else. The devices of these tests
//! speak MQTT 5.0 and MQTT 3.1.1 over TCP, in bytes written out from the
//! packet layouts of the two standards; "5.0" is the OASIS Standard "MQTT
//! Version 5.0" (7 March 2019), "3.1.1" the OASIS Standard "MQTT Version
//! 3.1.1" (29 October 2014).
//!
//! A message is in the hands of the local client by the time the server has
//! answered for it: the PUBACK of a device, the return of a local `publish`
//! or `subscribe`. So the tests can say that nothing more is there without
//! waiting for it ([`Ear::is_empty`]). Where the end of a connection is what
//! a test is about, it waits, with the upper bound [`WAIT`].
#![cfg(feature = "runtime")]

use bytes::Bytes;
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::hooks::{BrokerHook, PublishDecision, PublishEvent};
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{
    Accepted, LocalClient, LocalClientError, Message, Publisher, Server,
};
use futures_util::FutureExt;
use std::future::Future;
use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio::task::coop::unconstrained;
use tokio::time::timeout;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(60);

const VERSIONS: [Version; 2] = [Version::V5, Version::V311];

/// Every `QoS`, with its number on the wire.
const EVERY_QOS: [(QoS, u8); 3] = [
    (QoS::AtMostOnce, 0),
    (QoS::AtLeastOnce, 1),
    (QoS::ExactlyOnce, 2),
];

/// Take `step`, or fail the test when it is not done within [`WAIT`].
async fn within<F: Future>(what: &str, step: F) -> Result<F::Output, TestError> {
    timeout(WAIT, step)
        .await
        .map_err(|_| format!("{what}: not within {} seconds", WAIT.as_secs()).into())
}

// ---- packets ----------------------------------------------------------------------

/// A control packet: first header byte, the Remaining Length in the
/// variable-length encoding (5.0 §1.5.5, 3.1.1 §2.2.3), then the body.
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

/// A length-prefixed field (5.0 §1.5.4, 3.1.1 §1.5.3).
fn field(bytes: &[u8]) -> Vec<u8> {
    let mut out = u16::try_from(bytes.len())
        .unwrap_or(u16::MAX)
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(bytes);
    out
}

/// What a device puts into its CONNECT.
#[derive(Clone, Copy)]
struct Hello {
    client_id: &'static str,
    /// Clean Start (5.0 §3.1.2.4), Clean Session (3.1.1 §3.1.2.4).
    clean: bool,
    keep_alive: u16,
    /// Will Topic, Will Payload and Will Retain, at `QoS` 1.
    will: Option<(&'static str, &'static [u8], bool)>,
    /// User name and password.
    sign_in: Option<(&'static str, &'static str)>,
}

impl Hello {
    const fn new(client_id: &'static str) -> Self {
        Self {
            client_id,
            clean: true,
            keep_alive: 0,
            will: None,
            sign_in: None,
        }
    }

    /// A lamp whose Will says that it is gone.
    const fn with_will(client_id: &'static str) -> Self {
        let mut hello = Self::new(client_id);
        hello.will = Some(("tele/lamp/LWT", b"Offline", true));
        hello
    }
}

/// The protocol version a device speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Version {
    V5,
    V311,
}

impl Version {
    /// An empty property block where 5.0 has one, nothing in 3.1.1.
    const fn no_properties(self) -> &'static [u8] {
        match self {
            Self::V5 => &[0x00],
            Self::V311 => &[],
        }
    }

    /// CONNECT (§3.1).
    fn connect(self, hello: &Hello) -> Vec<u8> {
        let level = match self {
            Self::V5 => 0x05,
            Self::V311 => 0x04,
        };
        let mut flags = if hello.clean { 0x02 } else { 0x00 };
        let mut payload = field(hello.client_id.as_bytes());
        if let Some((topic, message, retain)) = hello.will {
            flags |= if retain { 0x2c } else { 0x0c };
            payload.extend_from_slice(self.no_properties());
            payload.extend(field(topic.as_bytes()));
            payload.extend(field(message));
        }
        if let Some((name, password)) = hello.sign_in {
            flags |= 0xc0;
            payload.extend(field(name.as_bytes()));
            payload.extend(field(password.as_bytes()));
        }
        let mut body = field(b"MQTT");
        body.extend_from_slice(&[level, flags]);
        body.extend_from_slice(&hello.keep_alive.to_be_bytes());
        body.extend_from_slice(self.no_properties());
        body.extend(payload);
        packet(0x10, &body)
    }

    /// The CONNACK that refuses a client identifier: Reason Code 0x85 (5.0
    /// §3.2.2.2), return code 0x02 (3.1.1 §3.2.2.3).
    const fn identifier_refused(self) -> &'static [u8] {
        match self {
            Self::V5 => &[0x20, 0x03, 0x00, 0x85, 0x00],
            Self::V311 => &[0x20, 0x02, 0x00, 0x02],
        }
    }

    /// The CONNACK that refuses a sign-in: Reason Code 0x86, return code
    /// 0x04.
    const fn sign_in_refused(self) -> &'static [u8] {
        match self {
            Self::V5 => &[0x20, 0x03, 0x00, 0x86, 0x00],
            Self::V311 => &[0x20, 0x02, 0x00, 0x04],
        }
    }

    /// PUBLISH (§3.3). Above `QoS` 0 it has a packet identifier.
    fn publish(self, topic: &str, payload: &[u8], qos: u8, retain: bool, id: u16) -> Vec<u8> {
        let mut body = field(topic.as_bytes());
        if qos > 0 {
            body.extend_from_slice(&id.to_be_bytes());
        }
        body.extend_from_slice(self.no_properties());
        body.extend_from_slice(payload);
        packet(0x30 | (qos << 1) | u8::from(retain), &body)
    }

    /// SUBSCRIBE to `filter` with packet identifier 1 (§3.8).
    fn subscribe(self, filter: &str, qos: u8) -> Vec<u8> {
        let mut body = vec![0x00, 0x01];
        body.extend_from_slice(self.no_properties());
        body.extend(field(filter.as_bytes()));
        body.push(qos);
        packet(0x82, &body)
    }
}

// ---- a device on the network --------------------------------------------------------

/// A device with a TCP connection to the server.
struct Device {
    version: Version,
    stream: TcpStream,
}

impl Device {
    async fn send(&mut self, bytes: &[u8]) -> TestResult {
        within("sending", self.stream.write_all(bytes)).await??;
        Ok(())
    }

    /// The next packet from the server as raw bytes, or `None` once it has
    /// ended the connection.
    async fn next(&mut self) -> Result<Option<Vec<u8>>, TestError> {
        within("the next packet from the server", async {
            let mut frame = vec![0_u8];
            match self.stream.read_exact(&mut frame).await {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(None),
                Err(error) => return Err(error.into()),
            }
            let mut remaining = 0_usize;
            let mut shift = 0_u32;
            loop {
                let digit = self.stream.read_u8().await?;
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
            self.stream.read_exact(&mut frame[start..]).await?;
            Ok(Some(frame))
        })
        .await?
    }

    /// The next packet must be exactly `expected`.
    async fn expect(&mut self, expected: &[u8]) -> TestResult {
        let received = self.next().await?;
        assert_eq!(received.as_deref(), Some(expected), "{:?}", self.version);
        Ok(())
    }

    /// The first header byte of the next packet must be `first`.
    async fn expect_first(&mut self, first: u8) -> TestResult {
        let frame = self.next().await?;
        let received = frame.as_ref().and_then(|frame| frame.first()).copied();
        assert_eq!(received, Some(first), "{:?}: {frame:02x?}", self.version);
        Ok(())
    }

    /// The server must end the connection without another packet.
    async fn expect_end(&mut self) -> TestResult {
        assert_eq!(self.next().await?, None, "{:?}", self.version);
        Ok(())
    }

    /// PINGREQ must be answered next (§3.12, §3.13): nothing else was on its
    /// way to this device.
    async fn expect_nothing(&mut self) -> TestResult {
        self.send(&[0xc0, 0x00]).await?;
        self.expect(&[0xd0, 0x00]).await
    }

    /// Publish, and wait until the server has taken the message: for the
    /// PUBACK (§3.4), for PUBREC and PUBCOMP (§3.5 to §3.7), and at `QoS` 0,
    /// which has no answer, for that of a PINGREQ.
    async fn publish(&mut self, topic: &str, payload: &[u8], qos: u8, retain: bool) -> TestResult {
        let message = self.version.publish(topic, payload, qos, retain, 7);
        self.send(&message).await?;
        match qos {
            0 => self.expect_nothing().await,
            1 => self.expect_first(0x40).await,
            _ => {
                self.expect_first(0x50).await?;
                self.send(&[0x62, 0x02, 0x00, 0x07]).await?;
                self.expect_first(0x70).await
            }
        }
    }

    async fn subscribe(&mut self, filter: &str, qos: u8) -> TestResult {
        self.send(&self.version.subscribe(filter, qos)).await?;
        self.expect_first(0x90).await
    }
}

// ---- the server, and a client in its process -----------------------------------------

/// A server with a TCP listener.
struct Served {
    server: Arc<Server>,
    address: SocketAddr,
    serving: JoinHandle<io::Result<()>>,
}

/// A broker that anyone may use.
fn open_broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Broker::new(BrokerConfig::default(), auth)
}

impl Served {
    async fn start(server: Server) -> Result<Self, TestError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let server = Arc::new(server);
        let accepting = server.clone();
        let serving = tokio::spawn(async move { accepting.serve_tcp(listener).await });
        Ok(Self {
            server,
            address,
            serving,
        })
    }

    async fn open() -> Result<Self, TestError> {
        Self::start(Server::new(open_broker())).await
    }

    /// A connection that has sent its CONNECT.
    async fn said(&self, version: Version, hello: &Hello) -> Result<Device, TestError> {
        let stream = within("a connection", TcpStream::connect(self.address)).await??;
        let mut device = Device { version, stream };
        device.send(&version.connect(hello)).await?;
        Ok(device)
    }

    /// A device whose CONNECT has been accepted: the CONNACK (§3.2) has 0x00
    /// for the Reason Code or return code.
    async fn device(&self, version: Version, hello: &Hello) -> Result<Device, TestError> {
        let mut device = self.said(version, hello).await?;
        let connack = device.next().await?.ok_or("closed instead of a CONNACK")?;
        assert_eq!(connack.first(), Some(&0x20));
        assert_eq!(connack.get(3), Some(&0x00), "{connack:02x?}");
        Ok(device)
    }

    async fn local(&self, name: &str) -> Result<LocalClient, TestError> {
        Ok(within("a local client", self.server.local_client(name)).await??)
    }

    /// A local client that is subscribed to `filters`.
    async fn hub(&self, filters: &[&str]) -> Result<LocalClient, TestError> {
        let hub = self.local("hub").await?;
        for filter in filters {
            within("a subscription", hub.subscribe(filter)).await??;
        }
        Ok(hub)
    }
}

/// What the tests ask a local client.
trait Ear {
    /// The next message; the end is an error.
    async fn hear(&mut self) -> Result<Message, TestError>;
    /// Whether there is nothing to take at the moment.
    fn is_empty(&mut self) -> bool;
    /// Everything that is there without waiting.
    fn all(&mut self) -> Vec<Message>;
}

impl Ear for LocalClient {
    async fn hear(&mut self) -> Result<Message, TestError> {
        let message = within("a message", self.next()).await?;
        message.ok_or_else(|| "the client has ended".into())
    }

    fn is_empty(&mut self) -> bool {
        unconstrained(self.next()).now_or_never().is_none()
    }

    fn all(&mut self) -> Vec<Message> {
        let mut all = Vec::new();
        while let Some(Some(message)) = unconstrained(self.next()).now_or_never() {
            all.push(message);
        }
        all
    }
}

/// A live message at `QoS` 1, with nothing missing in front of it.
fn live(topic: &str, payload: &[u8]) -> Message {
    Message {
        topic: topic.to_owned(),
        payload: Bytes::copy_from_slice(payload),
        qos: QoS::AtLeastOnce,
        retained: false,
        missed: 0,
    }
}

/// The same, sent because of a subscription.
fn stored(topic: &str, payload: &[u8]) -> Message {
    Message {
        retained: true,
        ..live(topic, payload)
    }
}

/// Publish at `QoS` 1.
async fn say(
    publisher: &Publisher,
    topic: &str,
    payload: &'static str,
) -> Result<Accepted, TestError> {
    let outcome = publisher.publish(topic, payload, QoS::AtLeastOnce);
    Ok(within("a publication", outcome).await??)
}

// ---- what the client hears -------------------------------------------------------------

#[tokio::test]
async fn a_local_client_hears_what_devices_publish() -> TestResult {
    for version in VERSIONS {
        let home = Served::open().await?;
        let mut hub = home.hub(&["stat/#", "raw"]).await?;
        let mut lamp = home.device(version, &Hello::new("lamp")).await?;
        for (qos, number) in EVERY_QOS {
            lamp.publish("stat/lamp/POWER", b"ON", number, false)
                .await?;
            let expected = Message {
                qos,
                ..live("stat/lamp/POWER", b"ON")
            };
            assert_eq!(hub.hear().await?, expected, "{version:?}");
        }
        // Whatever the payload is, also nothing; and a topic nobody asked
        // for stays outside.
        lamp.publish("raw", &[0x00, 0xff, 0xfe], 1, false).await?;
        lamp.publish("raw", b"", 1, false).await?;
        lamp.publish("tele/lamp/STATE", b"{}", 1, false).await?;
        assert_eq!(
            hub.all(),
            [live("raw", &[0x00, 0xff, 0xfe]), live("raw", b"")],
            "{version:?}"
        );
    }
    Ok(())
}

/// The properties of a 5.0 message (§3.3.2.3) are left out. Nothing else is.
#[tokio::test]
async fn a_message_with_properties_arrives_without_them() -> TestResult {
    let home = Served::open().await?;
    let mut hub = home.hub(&["t"]).await?;
    let mut meter = home.device(Version::V5, &Hello::new("meter")).await?;
    // Packet identifier 7; the Payload Format Indicator (0x01) and a User
    // Property (0x26), nine bytes together.
    let mut body = field(b"t");
    body.extend_from_slice(&[0x00, 0x07, 0x09, 0x01, 0x01]);
    body.extend_from_slice(&[0x26, 0x00, 0x01, b'a', 0x00, 0x01, b'b']);
    body.extend_from_slice(b"21.5");
    meter.send(&packet(0x32, &body)).await?;
    meter.expect_first(0x40).await?;
    assert_eq!(hub.all(), [live("t", b"21.5")]);
    Ok(())
}

/// 5.0 §3.3.1.3 `[MQTT-3.3.1-9]`, 3.1.1 `[MQTT-3.3.1-6]`.
#[tokio::test]
async fn what_a_topic_said_last_comes_with_the_subscription() -> TestResult {
    for version in VERSIONS {
        let home = Served::open().await?;
        let mut lamp = home.device(version, &Hello::new("lamp")).await?;
        lamp.publish("tele/lamp/LWT", b"Offline", 1, true).await?;
        lamp.publish("tele/lamp/LWT", b"Online", 1, true).await?;
        lamp.publish("tele/lamp/STATE", b"{}", 1, false).await?;
        lamp.publish("tele/old/LWT", b"Online", 1, true).await?;
        lamp.publish("tele/old/LWT", b"", 1, true).await?;

        // From before there was a client: the last retained message, not
        // the one before, not one without RETAIN, and not one that was
        // removed.
        let mut hub = home.hub(&["tele/#"]).await?;
        assert_eq!(hub.all(), [stored("tele/lamp/LWT", b"Online")]);
        // From now on it is live, whether or not it is to be retained.
        lamp.publish("tele/lamp/LWT", b"Offline", 1, true).await?;
        assert_eq!(hub.all(), [live("tele/lamp/LWT", b"Offline")]);

        // Subscribing again asks for them again (5.0 [MQTT-3.8.4-4], 3.1.1
        // [MQTT-3.8.4-3]) and does not double what is live.
        hub.subscribe("tele/#").await?;
        assert_eq!(hub.all(), [stored("tele/lamp/LWT", b"Offline")]);
        lamp.publish("tele/lamp/STATE", b"{}", 1, false).await?;
        assert_eq!(hub.all(), [live("tele/lamp/STATE", b"{}")]);
    }
    Ok(())
}

/// 5.0 §3.3.4 `[MQTT-3.3.4-2]`, 3.1.1 §3.3.5 `[MQTT-3.3.5-1]`: the broker
/// sends one copy however many subscriptions match. The retained messages
/// belong to a subscription, and each brings its own.
#[tokio::test]
async fn overlapping_subscriptions_bring_a_live_message_once() -> TestResult {
    let home = Served::open().await?;
    let mut lamp = home.device(Version::V311, &Hello::new("lamp")).await?;
    lamp.publish("tele/lamp/LWT", b"Online", 1, true).await?;
    let mut hub = home.hub(&["tele/#", "tele/+/LWT", "#"]).await?;
    let online = || stored("tele/lamp/LWT", b"Online");
    assert_eq!(hub.all(), [online(), online(), online()]);
    lamp.publish("tele/lamp/LWT", b"Offline", 1, true).await?;
    assert_eq!(hub.all(), [live("tele/lamp/LWT", b"Offline")]);
    Ok(())
}

/// 5.0 and 3.1.1 §3.10.4.
#[tokio::test]
async fn unsubscribing_ends_one_subscription_from_then_on() -> TestResult {
    let home = Served::open().await?;
    let mut hub = home.hub(&["stat/#", "stat/lamp/POWER"]).await?;
    let mut lamp = home.device(Version::V5, &Hello::new("lamp")).await?;
    lamp.publish("stat/lamp/POWER", b"1", 1, false).await?;
    // Only a filter that is written the same is meant.
    assert!(!hub.unsubscribe("stat/lamp/+").await?);
    assert!(hub.unsubscribe("stat/#").await?);
    assert!(!hub.unsubscribe("stat/#").await?);
    // The other subscription goes on.
    lamp.publish("stat/lamp/POWER", b"2", 1, false).await?;
    lamp.publish("stat/lamp/RESULT", b"3", 1, false).await?;
    assert!(hub.unsubscribe("stat/lamp/POWER").await?);
    lamp.publish("stat/lamp/POWER", b"4", 1, false).await?;
    // What had arrived before is still handed out.
    assert_eq!(
        hub.all(),
        [live("stat/lamp/POWER", b"1"), live("stat/lamp/POWER", b"2")]
    );
    Ok(())
}

#[tokio::test]
async fn its_own_messages_come_back_only_if_it_subscribed_to_them() -> TestResult {
    let home = Served::open().await?;
    let mut hub = home.hub(&["stat/#"]).await?;
    let publisher = hub.publisher();
    say(&publisher, "cmnd/lamp/POWER", "ON").await?;
    assert!(hub.is_empty());
    say(&publisher, "stat/lamp/POWER", "ON").await?;
    assert_eq!(hub.all(), [live("stat/lamp/POWER", b"ON")]);
    Ok(())
}

// ---- a device that is gone ---------------------------------------------------------------

/// 5.0 §3.1.2.5 `[MQTT-3.1.2-8]`, 3.1.1 §3.1.2.5 `[MQTT-3.1.2-8]`: the Will
/// is published when the connection ends without the DISCONNECT that
/// discards it.
#[tokio::test]
async fn the_will_of_a_device_that_is_cut_off_is_heard() -> TestResult {
    for version in VERSIONS {
        let home = Served::open().await?;
        let mut hub = home.hub(&["tele/+/LWT"]).await?;
        let mut lamp = home.device(version, &Hello::with_will("lamp")).await?;
        lamp.publish("tele/lamp/LWT", b"Online", 1, true).await?;
        assert_eq!(hub.hear().await?, live("tele/lamp/LWT", b"Online"));

        drop(lamp);
        assert_eq!(hub.hear().await?, live("tele/lamp/LWT", b"Offline"));
        // It was to be retained: whoever subscribes later learns it too.
        let mut portal = home.local("portal").await?;
        portal.subscribe("tele/#").await?;
        assert_eq!(portal.all(), [stored("tele/lamp/LWT", b"Offline")]);
        assert!(hub.is_empty(), "{version:?}: the Will comes once");
    }
    Ok(())
}

/// 5.0 and 3.1.1 §3.1.2.10: one and a half times the Keep Alive without a
/// control packet, and the device is gone.
#[tokio::test]
async fn the_will_of_a_device_that_falls_silent_is_heard() -> TestResult {
    for version in VERSIONS {
        let home = Served::open().await?;
        let mut hub = home.hub(&["tele/+/LWT"]).await?;
        let hello = Hello {
            keep_alive: 1,
            ..Hello::with_will("lamp")
        };
        // The connection stays open on the side of the device.
        let _lamp = home.device(version, &hello).await?;
        assert_eq!(hub.hear().await?, live("tele/lamp/LWT", b"Offline"));
    }
    Ok(())
}

/// 5.0 `[MQTT-3.1.4-3]`, 3.1.1 `[MQTT-3.1.4-2]`: the existing connection of
/// a client identifier is closed when it connects again.
#[tokio::test]
async fn the_will_of_a_device_that_connects_a_second_time_is_heard() -> TestResult {
    for version in VERSIONS {
        let home = Served::open().await?;
        let mut hub = home.hub(&["tele/+/LWT"]).await?;
        let _old = home.device(version, &Hello::with_will("lamp")).await?;
        let _new = home.device(version, &Hello::new("lamp")).await?;
        assert_eq!(hub.all(), [live("tele/lamp/LWT", b"Offline")]);
    }
    Ok(())
}

/// A normal DISCONNECT discards the Will in both versions; a 5.0 device can
/// ask for it with Reason Code 0x04 (5.0 §3.14.2.1).
#[tokio::test]
async fn a_device_that_says_goodbye_leaves_no_will_unless_it_asks_for_it() -> TestResult {
    let home = Served::open().await?;
    let mut hub = home.hub(&["tele/+/LWT"]).await?;
    for version in VERSIONS {
        let mut lamp = home.device(version, &Hello::with_will("lamp")).await?;
        lamp.send(&[0xe0, 0x00]).await?;
        // The server has dealt with the end by the time it ends the
        // connection.
        lamp.expect_end().await?;
        assert!(hub.is_empty(), "{version:?}");
    }
    let mut lamp = home.device(Version::V5, &Hello::with_will("lamp")).await?;
    lamp.send(&[0xe0, 0x01, 0x04]).await?;
    lamp.expect_end().await?;
    assert_eq!(hub.all(), [live("tele/lamp/LWT", b"Offline")]);
    Ok(())
}

// ---- what the client says ------------------------------------------------------------------

#[tokio::test]
async fn devices_get_what_a_local_client_publishes() -> TestResult {
    let home = Served::open().await?;
    let hub = home.hub(&[]).await?;
    let publisher = hub.publisher();
    for version in VERSIONS {
        let mut lamp = home.device(version, &Hello::new("lamp")).await?;
        lamp.subscribe("cmnd/lamp/+", 2).await?;
        // The packets of a server that has sent this device no other
        // message above QoS 0: their identifiers are 1 and 2.
        for (qos, number) in EVERY_QOS {
            let outcome = publisher.publish("cmnd/lamp/POWER", "TOGGLE", qos);
            assert_eq!(outcome.await?, Accepted::ForSubscribers);
            let id = u16::from(number);
            let expected = version.publish("cmnd/lamp/POWER", b"TOGGLE", number, false, id);
            lamp.expect(&expected).await?;
        }
        // Not retained: a lamp that connects again would toggle once more.
        let mut again = home.device(version, &Hello::new("again")).await?;
        again.subscribe("cmnd/#", 0).await?;
        again.expect_nothing().await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_retained_message_waits_for_devices_that_come_later() -> TestResult {
    for version in VERSIONS {
        let home = Served::open().await?;
        let hub = home.hub(&[]).await?;
        let publisher = hub.publisher();
        let mode = publisher.publish_retained("home/mode", "night", QoS::AtLeastOnce);
        assert_eq!(mode.await?, Accepted::NoSubscribers);

        let mut display = home.device(version, &Hello::new("display")).await?;
        display.subscribe("home/#", 0).await?;
        let expected = version.publish("home/mode", b"night", 0, true, 0);
        display.expect(&expected).await?;

        // Nothing at all removes it. Who is subscribed gets that like any
        // other message (5.0 [MQTT-3.3.1-6], 3.1.1 [MQTT-3.3.1-10]).
        let nothing = publisher.publish_retained("home/mode", "", QoS::AtLeastOnce);
        assert_eq!(nothing.await?, Accepted::ForSubscribers);
        let expected = version.publish("home/mode", b"", 0, false, 0);
        display.expect(&expected).await?;
        let mut later = home.device(version, &Hello::new("later")).await?;
        later.subscribe("home/#", 0).await?;
        later.expect_nothing().await?;
    }
    Ok(())
}

/// The empty message that removes one as well would be heard.
#[tokio::test]
async fn nobody_hears_that_a_retained_message_is_forgotten() -> TestResult {
    let home = Served::open().await?;
    let mut hub = home.hub(&["cmnd/#"]).await?;
    let publisher = hub.publisher();
    for topic in ["cmnd/tap", "cmnd/lamp"] {
        publisher
            .publish_retained(topic, "OFF", QoS::AtLeastOnce)
            .await?;
    }
    publisher.forget_retained("cmnd/tap").await?;
    let heard = [live("cmnd/tap", b"OFF"), live("cmnd/lamp", b"OFF")];
    assert_eq!(hub.all(), heard);
    let mut later = home.local("later").await?;
    later.subscribe("cmnd/#").await?;
    assert_eq!(later.all(), [stored("cmnd/lamp", b"OFF")]);
    drop(hub);
    let closed = publisher.forget_retained("cmnd/lamp").await;
    assert_eq!(closed, Err(LocalClientError::Closed));
    Ok(())
}

/// What `publish` returns says that the broker has the message, and whether
/// anybody is subscribed to it (5.0 §3.4.2.1, 0x00 and 0x10).
#[tokio::test]
async fn a_publisher_learns_that_nobody_listens() -> TestResult {
    let home = Served::open().await?;
    let hub = home.hub(&[]).await?;
    let publisher = hub.publisher();
    let toggled = say(&publisher, "cmnd/lamp/POWER", "TOGGLE").await?;
    assert_eq!(toggled, Accepted::NoSubscribers);

    let mut lamp = home.device(Version::V311, &Hello::new("lamp")).await?;
    lamp.subscribe("cmnd/lamp/+", 1).await?;
    let toggled = say(&publisher, "cmnd/lamp/POWER", "TOGGLE").await?;
    assert_eq!(toggled, Accepted::ForSubscribers);
    Ok(())
}

#[tokio::test]
async fn publishers_can_be_used_from_many_tasks() -> TestResult {
    const TASKS: usize = 8;
    const MESSAGES: usize = 100;
    let home = Served::open().await?;
    let mut hub = home.hub(&["from/#"]).await?;
    let mut lamp = home.device(Version::V5, &Hello::new("lamp")).await?;
    lamp.subscribe("from/#", 0).await?;
    let mut tasks = Vec::new();
    for task in 0..TASKS {
        let publisher = hub.publisher();
        tasks.push(tokio::spawn(async move {
            let topic = format!("from/{task}");
            for number in 0..MESSAGES {
                let payload = number.to_string();
                publisher.publish(&topic, payload, QoS::AtMostOnce).await?;
            }
            Ok::<(), LocalClientError>(())
        }));
    }
    for task in tasks {
        within("a task that publishes", task).await???;
    }
    // Every message has arrived at both, and what comes from one publisher
    // comes in its order (5.0 [MQTT-4.6.0-5], 3.1.1 [MQTT-4.6.0-6]).
    let mut next = [0; TASKS];
    for message in hub.all() {
        let device = Version::V5.publish(&message.topic, &message.payload, 0, false, 0);
        lamp.expect(&device).await?;
        let task: usize = message.topic.trim_start_matches("from/").parse()?;
        assert_eq!(message.payload, next[task].to_string());
        next[task] += 1;
    }
    assert_eq!(next, [MESSAGES; TASKS]);
    Ok(())
}

// ---- who may, and who is who -----------------------------------------------------------------

/// A broker that knows the user "anna" and has no rights for anybody.
fn closed_broker() -> Broker {
    let mut auth = Authenticator::default();
    auth.add_user("anna", b"secret");
    Broker::new(BrokerConfig::default(), auth)
}

#[tokio::test]
async fn a_local_client_needs_no_sign_in_and_opens_the_server_to_nobody() -> TestResult {
    let home = Served::start(Server::new(closed_broker())).await?;
    let mut hub = home.hub(&["#"]).await?;
    say(&hub.publisher(), "stat/lamp/POWER", "ON").await?;
    assert_eq!(hub.all(), [live("stat/lamp/POWER", b"ON")]);
    // On the network everything is as it was: no sign-in, no connection,
    // whatever the identifier.
    for version in VERSIONS {
        for client_id in ["lamp", "hub", "$local/hub"] {
            let mut device = home.said(version, &Hello::new(client_id)).await?;
            device.expect(version.sign_in_refused()).await?;
            device.expect_end().await?;
        }
    }
    Ok(())
}

/// 5.0 §3.1.3.1 `[MQTT-3.1.3-8]`: Reason Code 0x85, Client Identifier not
/// valid; 3.1.1 §3.1.3.1 `[MQTT-3.1.3-9]`: return code 0x02, identifier
/// rejected; then the connection is closed.
#[tokio::test]
async fn a_device_cannot_take_the_place_of_a_local_client() -> TestResult {
    let home = Served::open().await?;
    let mut hub = home.hub(&["stat/#"]).await?;
    for version in VERSIONS {
        for clean in [true, false] {
            let hello = Hello {
                clean,
                ..Hello::with_will("$local/hub")
            };
            let mut device = home.said(version, &hello).await?;
            device.expect(version.identifier_refused()).await?;
            device.expect_end().await?;
        }
        // The local client is not touched, and a device that is called
        // "hub" is a client of its own.
        let mut other = home.device(version, &Hello::new("hub")).await?;
        other.publish("stat/hub/POWER", b"ON", 1, false).await?;
        assert_eq!(hub.all(), [live("stat/hub/POWER", b"ON")], "{version:?}");
    }
    Ok(())
}

#[tokio::test]
async fn two_local_clients_have_two_names() -> TestResult {
    let home = Served::open().await?;
    let mut hub = home.hub(&["stat/#"]).await?;
    let second = home.server.local_client("hub").await;
    assert_eq!(second.err(), Some(LocalClientError::NameInUse));
    // Another one is a client of its own, and each gets its copy.
    let mut portal = home.local("portal").await?;
    portal.subscribe("#").await?;
    say(&portal.publisher(), "stat/lamp/POWER", "ON").await?;
    assert_eq!(hub.all(), [live("stat/lamp/POWER", b"ON")]);
    assert_eq!(portal.all(), [live("stat/lamp/POWER", b"ON")]);
    Ok(())
}

// ---- a client that is too slow -------------------------------------------------------------------

/// The local client does not take a message while 64 of 64 KiB arrive, and
/// 1 MiB may wait. The devices next to it get every one, in order, and the
/// server answers as if nothing were the matter.
#[tokio::test]
async fn a_local_client_that_takes_nothing_holds_nobody_up() -> TestResult {
    const MESSAGES: usize = 64;
    let server = Server::new(open_broker()).with_max_queued_bytes(1024 * 1024);
    let home = Served::start(server).await?;
    let mut hub = home.hub(&["data"]).await?;
    let mut readers = Vec::new();
    for (version, client_id) in [(Version::V5, "new"), (Version::V311, "old")] {
        let mut reader = home.device(version, &Hello::new(client_id)).await?;
        reader.subscribe("data", 0).await?;
        readers.push(reader);
    }
    let mut camera = home.device(Version::V5, &Hello::new("camera")).await?;
    let picture = |number: usize| {
        let mut picture = vec![0x5a_u8; 64 * 1024];
        picture[..8].copy_from_slice(format!("{number:08}").as_bytes());
        picture
    };
    for number in 0..MESSAGES {
        camera.publish("data", &picture(number), 1, false).await?;
        for reader in &mut readers {
            let expected = reader
                .version
                .publish("data", &picture(number), 0, false, 0);
            let received = reader.next().await?;
            assert!(received == Some(expected), "message {number}");
        }
    }

    // Fifteen of them fit, the last ones: 64 KiB each, a little for what is
    // counted on top, and 1 MiB in all.
    let received = hub.all();
    assert_eq!(received.len(), 15);
    let first = MESSAGES - received.len();
    assert_eq!(received[0].missed, u64::try_from(first)?);
    for (message, number) in received.iter().zip(first..) {
        assert!(message.payload == picture(number), "message {number}");
        assert_eq!(message.missed == 0, number != first);
    }
    // It has caught up, and nothing is missing any more.
    camera.publish("data", b"now", 1, false).await?;
    assert_eq!(hub.all(), [live("data", b"now")]);
    Ok(())
}

/// Of a state the last message counts. A meter that does not stop talking
/// costs no lamp its state.
#[tokio::test]
async fn a_slow_client_hears_the_last_word_of_every_device() -> TestResult {
    const LAMPS: usize = 50;
    const READINGS: usize = 5000;
    let server = Server::new(open_broker()).with_max_queued_bytes(64 * 1024);
    let home = Served::start(server).await?;
    let mut hub = home.hub(&["#"]).await?;
    let others = home.local("others").await?;
    let devices = others.publisher();

    for lamp in 0..LAMPS {
        for state in ["OFF", "ON"] {
            let topic = format!("stat/lamp-{lamp}/POWER");
            say(&devices, &topic, state).await?;
        }
    }
    for reading in 0..READINGS {
        let outcome = devices.publish("tele/meter/SENSOR", reading.to_string(), QoS::AtMostOnce);
        outcome.await?;
    }

    let received = hub.all();
    for lamp in 0..LAMPS {
        let topic = format!("stat/lamp-{lamp}/POWER");
        let last = received.iter().rfind(|message| message.topic == topic);
        assert_eq!(last.map(|last| &last.payload[..]), Some(&b"ON"[..]));
    }
    let last = received.last().ok_or("nothing was received")?;
    assert_eq!(last.payload, (READINGS - 1).to_string());
    // What is missing has been counted.
    let missed: u64 = received.iter().map(|message| message.missed).sum();
    assert!(missed > 0);
    assert_eq!(
        u64::try_from(received.len())? + missed,
        u64::try_from(2 * LAMPS + READINGS)?
    );
    Ok(())
}

/// The retained messages of a subscription arrive all at once. What does not
/// fit is missing and counted like everything else, and can be asked for in
/// smaller portions.
#[tokio::test]
async fn retained_messages_that_do_not_fit_can_be_asked_for_again() -> TestResult {
    const LAMPS: usize = 100;
    let server = Server::new(open_broker()).with_max_queued_bytes(64 * 1024);
    let home = Served::start(server).await?;
    let others = home.local("others").await?;
    let devices = others.publisher();
    let state = "x".repeat(1024);
    for lamp in 0..LAMPS {
        let topic = format!("tele/lamp-{lamp}/STATE");
        let kept = devices.publish_retained(&topic, state.clone(), QoS::AtLeastOnce);
        assert_eq!(kept.await?, Accepted::NoSubscribers);
    }

    let mut hub = home.hub(&["tele/#"]).await?;
    let received = hub.all();
    let missed: u64 = received.iter().map(|message| message.missed).sum();
    assert!(missed > 0);
    assert_eq!(
        u64::try_from(received.len())? + missed,
        u64::try_from(LAMPS)?
    );
    for lamp in 0..LAMPS {
        let topic = format!("tele/lamp-{lamp}/STATE");
        hub.subscribe(&topic).await?;
        assert_eq!(hub.all(), [stored(&topic, state.as_bytes())]);
    }
    Ok(())
}

// ---- what is not taken ------------------------------------------------------------------------------

#[tokio::test]
async fn topics_and_filters_that_are_not_valid_are_refused() -> TestResult {
    let home = Served::open().await?;
    let mut hub = home.hub(&["t"]).await?;
    let publisher = hub.publisher();
    let too_long = "t".repeat(65_536);
    // 5.0 and 3.1.1 §4.7.1 and §4.7.3.
    for topic in ["", "a/+", "a/#", "+", "a\0", &too_long] {
        for (qos, _) in EVERY_QOS {
            let refused = publisher.publish(topic, "x", qos).await;
            assert_eq!(refused, Err(LocalClientError::InvalidTopic));
        }
    }
    for filter in ["", "a/#/b", "a#", "a+", "a\0", &too_long] {
        let refused = hub.subscribe(filter).await;
        assert_eq!(refused, Err(LocalClientError::InvalidFilter));
        assert!(!hub.unsubscribe(filter).await?);
    }
    // The client goes on as before.
    say(&publisher, "t", "1").await?;
    assert_eq!(hub.all(), [live("t", b"1")]);
    Ok(())
}

/// What is too large from a device is too large from the process as well, to
/// the byte.
#[tokio::test]
async fn a_message_above_the_maximum_packet_size_is_refused() -> TestResult {
    let server = Server::new(open_broker()).with_max_packet_size(200);
    let home = Served::start(server).await?;
    let mut hub = home.hub(&["t"]).await?;
    let publisher = hub.publisher();
    for (qos, number) in EVERY_QOS {
        // The longest payload a 5.0 device can send in 200 bytes: without
        // the fixed header (one byte, and two for a Remaining Length of 128
        // and more), the topic name (three), the packet identifier and the
        // empty property block.
        let longest = 200 - 3 - 3 - if number > 0 { 2 } else { 0 } - 1;
        let payload = vec![0x5a; longest];
        let packet = Version::V5.publish("t", &payload, number, false, 7);
        assert_eq!(packet.len(), 200);
        let mut device = home.device(Version::V5, &Hello::new("device")).await?;
        device.publish("t", &payload, number, false).await?;
        assert_eq!(hub.hear().await?.payload, payload);

        let accepted = publisher.publish("t", payload.clone(), qos).await;
        assert_eq!(accepted, Ok(Accepted::ForSubscribers));
        assert_eq!(hub.hear().await?.payload, payload);

        // One byte more: DISCONNECT with Reason Code 0x95 for the device.
        let payload = vec![0x5a; longest + 1];
        let packet = Version::V5.publish("t", &payload, number, false, 8);
        device.send(&packet).await?;
        device.expect(&[0xe0, 0x02, 0x95, 0x00]).await?;
        let refused = publisher.publish("t", payload, qos).await;
        assert_eq!(refused, Err(LocalClientError::TooLarge));
        assert!(hub.is_empty());
    }
    Ok(())
}

/// Lets no message on "home/secret" pass.
struct Discreet;

impl BrokerHook for Discreet {
    fn on_publish(&self, event: &PublishEvent<'_>) -> PublishDecision {
        if event.topic == "home/secret" {
            PublishDecision::Reject
        } else {
            PublishDecision::Accept
        }
    }
}

#[tokio::test]
async fn a_message_the_hook_rejects_is_refused_at_every_qos() -> TestResult {
    let broker = open_broker().with_hook(Arc::new(Discreet));
    let home = Served::start(Server::new(broker)).await?;
    let mut hub = home.hub(&["#"]).await?;
    let publisher = hub.publisher();
    for (qos, _) in EVERY_QOS {
        let refused = publisher.publish("home/secret", "1", qos).await;
        assert_eq!(refused, Err(LocalClientError::Rejected));
    }
    assert!(hub.is_empty());
    Ok(())
}

// ---- the end -------------------------------------------------------------------------------------------

/// Wait until the runtime of the test has no more than `count` tasks.
async fn expect_tasks(count: usize) -> TestResult {
    within("the end of every task of the server", async {
        while Handle::current().metrics().num_alive_tasks() > count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
}

#[tokio::test]
async fn a_stop_hands_out_what_waits_and_then_ends_the_client() -> TestResult {
    let tasks = Handle::current().metrics().num_alive_tasks();
    let home = Served::open().await?;
    let mut hub = home.hub(&["#"]).await?;
    let publisher = hub.publisher();
    let mut lamp = home.device(Version::V5, &Hello::with_will("lamp")).await?;
    lamp.publish("stat/lamp/POWER", b"ON", 1, false).await?;
    let mut plug = home
        .device(Version::V311, &Hello::with_will("plug"))
        .await?;
    plug.publish("stat/plug/POWER", b"ON", 1, false).await?;

    within("the stop", home.server.stop()).await?;

    // What the devices said, and then the end. Their Wills are not among
    // it: the devices are well, it is the home that goes.
    assert_eq!(hub.hear().await?, live("stat/lamp/POWER", b"ON"));
    assert_eq!(hub.hear().await?, live("stat/plug/POWER", b"ON"));
    assert_eq!(within("the end", hub.next()).await?, None);
    assert_eq!(within("the end", hub.next()).await?, None);

    // Nothing can be done with it any more, and there will be no other.
    let closed = LocalClientError::Closed;
    let outcome = publisher.publish("t", "1", QoS::AtMostOnce).await;
    assert_eq!(outcome, Err(closed));
    let retained = publisher.publish_retained("t", "1", QoS::AtMostOnce).await;
    assert_eq!(retained, Err(closed));
    assert_eq!(hub.subscribe("t").await, Err(closed));
    assert_eq!(hub.unsubscribe("#").await, Err(closed));
    assert_eq!(home.server.local_client("late").await.err(), Some(closed));

    // The server did not wait for the client, and no task is left, although
    // client and publisher still exist.
    within("the end of the serve call", home.serving).await???;
    expect_tasks(tasks).await
}

#[tokio::test]
async fn a_client_that_waits_hears_of_the_stop() -> TestResult {
    let home = Served::open().await?;
    let mut hub = home.hub(&["#"]).await?;
    let waiting = tokio::spawn(async move { hub.next().await });
    // It waits, with nothing there to take.
    tokio::task::yield_now().await;
    within("the stop", home.server.stop()).await?;
    assert_eq!(within("the end of the client", waiting).await??, None);
    Ok(())
}

#[tokio::test]
async fn a_client_that_is_dropped_is_gone_at_once() -> TestResult {
    let home = Served::open().await?;
    let portal = home.local("portal").await?;
    let hub = home.hub(&["stat/#"]).await?;
    let publisher = hub.publisher();
    let heard = say(&portal.publisher(), "stat/lamp/POWER", "ON").await?;
    assert_eq!(heard, Accepted::ForSubscribers);

    drop(hub);
    // Its subscription is gone for everybody else ...
    let nobody = say(&portal.publisher(), "stat/lamp/POWER", "ON").await?;
    assert_eq!(nobody, Accepted::NoSubscribers);
    // ... a publisher does not keep it ...
    let outcome = publisher.publish("t", "1", QoS::AtMostOnce).await;
    assert_eq!(outcome, Err(LocalClientError::Closed));
    // ... and its name is free, for a client that starts with nothing.
    let mut hub = home.hub(&[]).await?;
    say(&portal.publisher(), "stat/lamp/POWER", "ON").await?;
    assert!(hub.is_empty());
    // The old publisher does not speak for the new client.
    let outcome = publisher.publish("t", "1", QoS::AtMostOnce).await;
    assert_eq!(outcome, Err(LocalClientError::Closed));
    Ok(())
}

#[tokio::test]
async fn a_client_that_is_closed_can_still_take_what_had_arrived() -> TestResult {
    let home = Served::open().await?;
    let mut hub = home.hub(&["stat/#"]).await?;
    let publisher = hub.publisher();
    say(&publisher, "stat/lamp/POWER", "ON").await?;
    hub.close().await;
    let outcome = publisher.publish("stat/lamp/POWER", "OFF", QoS::AtMostOnce);
    assert_eq!(outcome.await, Err(LocalClientError::Closed));
    // Another client can have the name now, and is not the same.
    let mut next = home.hub(&["stat/#"]).await?;
    say(&next.publisher(), "stat/lamp/POWER", "OFF").await?;
    assert_eq!(hub.hear().await?, live("stat/lamp/POWER", b"ON"));
    assert_eq!(within("the end", hub.next()).await?, None);
    // To close it again does nothing, and neither does dropping it.
    hub.close().await;
    drop(hub);
    assert_eq!(next.all(), [live("stat/lamp/POWER", b"OFF")]);
    say(&next.publisher(), "stat/lamp/POWER", "ON").await?;
    assert_eq!(next.all(), [live("stat/lamp/POWER", b"ON")]);
    Ok(())
}

/// Clients come and go on four threads while messages arrive for all of
/// them. Each hears its own messages and nothing of the one before it, and a
/// name is free as soon as its client has been dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clients_come_and_go_while_the_broker_is_busy() -> TestResult {
    const ROUNDS: usize = 200;
    let server = Arc::new(Server::new(open_broker()));
    let noise = server.local_client("noise").await?;
    let publisher = noise.publisher();
    let talking = tokio::spawn(async move {
        while publisher
            .publish("noise", "x", QoS::AtMostOnce)
            .await
            .is_ok()
        {
            tokio::task::yield_now().await;
        }
    });
    let mut tasks = Vec::new();
    for task in 0..4 {
        let server = server.clone();
        tasks.push(tokio::spawn(async move {
            let name = format!("client-{task}");
            for round in 0..ROUNDS {
                let mut client = server.local_client(&name).await?;
                client.subscribe("noise").await?;
                client.subscribe(&name).await?;
                let publisher = client.publisher();
                let said = publisher.publish(&name, round.to_string(), QoS::AtMostOnce);
                assert_eq!(said.await?, Accepted::ForSubscribers);
                loop {
                    let message = client.hear().await?;
                    if message.topic == name {
                        assert_eq!(message.payload, round.to_string());
                        break;
                    }
                }
            }
            Ok::<(), TestError>(())
        }));
    }
    for task in tasks {
        within("a task whose clients come and go", task).await???;
    }
    noise.close().await;
    within("the end of the noise", talking).await??;
    within("the stop", server.stop()).await
}

#[tokio::test]
async fn a_local_client_is_no_task() -> TestResult {
    let server = Server::new(open_broker());
    let tasks = Handle::current().metrics().num_alive_tasks();
    let hub = server.local_client("hub").await?;
    hub.subscribe("#").await?;
    say(&hub.publisher(), "t", "1").await?;
    drop(hub);
    assert_eq!(Handle::current().metrics().num_alive_tasks(), tasks);
    Ok(())
}
