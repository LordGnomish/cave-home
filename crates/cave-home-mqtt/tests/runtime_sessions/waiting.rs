// SPDX-License-Identifier: Apache-2.0
//! How many messages wait for a device that is away or slow, and what is in
//! the log when there are too many.
//!
//! Which messages go first is a matter of the broker and tested in `sessions`.

use super::{
    DUP, Device, Home, PUBACK, QOS_1, TestError, TestResult, VERSIONS, Version, ack, field,
    open_broker, packet,
};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::limits::SessionLimits;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{DEFAULT_MAX_WAITING_BYTES, DEFAULT_MAX_WAITING_MESSAGES, Server};
use std::fmt::{Debug, Write};
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::set_default;
use tracing::{Event, Metadata, Subscriber};

/// So many messages wait for a device.
const LIMIT: u32 = 10_000;

/// So many are under way to it besides, while it is connected.
const UNDER_WAY: u32 = 100;

impl Home {
    /// Publish these numbers, each on a topic of its own under "number".
    async fn say_numbers(&self, numbers: Range<u32>) -> TestResult {
        for number in numbers {
            let topic = format!("number/{number}");
            self.say(&topic, number.to_string(), QoS::AtLeastOnce)
                .await?;
        }
        Ok(())
    }
}

impl Device {
    /// These numbers must come next, in order and with the first header byte
    /// `first`. Each is acknowledged.
    async fn take_numbers(
        &mut self,
        version: Version,
        first: u8,
        numbers: Range<u32>,
    ) -> TestResult {
        for number in numbers {
            let message = self.next().await?.ok_or("closed instead of a message")?;
            let topic = format!("number/{number}");
            // The packet identifier follows the topic name; the Remaining
            // Length is one byte.
            let at = 4 + topic.len();
            let packet_id = message.get(at..at + 2).ok_or("no packet identifier")?;
            let packet_id = u16::from_be_bytes([packet_id[0], packet_id[1]]);
            let payload = number.to_string();
            let expected = version.publish(first, &topic, Some(packet_id), payload.as_bytes());
            if message != expected {
                return Err(format!("expected {expected:02x?}, got {message:02x?}").into());
            }
            self.send(&ack(PUBACK, packet_id)).await?;
        }
        Ok(())
    }
}

#[tokio::test]
async fn ten_thousand_messages_wait_for_a_device_that_is_away() -> TestResult {
    for version in VERSIONS {
        let home = Home::new().await?;
        let lamp = home.device(version, "lamp", "number/+", 1).await?;
        lamp.lost().await?;
        // Five more than are kept.
        home.say_numbers(0..LIMIT + 5).await?;
        let mut lamp = home.returned(version, "lamp").await?;
        lamp.take_numbers(version, QOS_1, 5..LIMIT + 5).await?;
        lamp.expect_nothing().await?;
        // There is room again.
        home.say_numbers(0..1).await?;
        lamp.take_numbers(version, QOS_1, 0..1).await?;
    }
    Ok(())
}

/// The device reads and does not acknowledge. Another one gets every message
/// meanwhile.
#[tokio::test]
async fn ten_thousand_messages_wait_for_a_device_that_acknowledges_nothing() -> TestResult {
    const MORE: u32 = 5;
    const ALL: u32 = UNDER_WAY + LIMIT + MORE;
    for version in VERSIONS {
        let home = Home::new().await?;
        let mut silent = home.device(version, "silent", "number/+", 1).await?;
        let mut plug = home.device(version, "plug", "number/+", 1).await?;
        for begin in (0..ALL).step_by(1000) {
            let round = begin..ALL.min(begin + 1000);
            home.say_numbers(round.clone()).await?;
            plug.take_numbers(version, QOS_1, round).await?;
        }
        // It is still served.
        for number in 0..UNDER_WAY {
            let topic = format!("number/{number}");
            let packet_id = u16::try_from(number + 1)?;
            let payload = number.to_string();
            let expected = version.publish(QOS_1, &topic, Some(packet_id), payload.as_bytes());
            silent.expect(&expected).await?;
        }
        silent.expect_nothing().await?;

        // When it comes back it acknowledges, and gets the last ones.
        silent.lost().await?;
        let mut silent = home.returned(version, "silent").await?;
        silent
            .take_numbers(version, QOS_1 | DUP, 0..UNDER_WAY)
            .await?;
        silent
            .take_numbers(version, QOS_1, UNDER_WAY + MORE..ALL)
            .await?;
        silent.expect_nothing().await?;
    }
    Ok(())
}

#[tokio::test]
async fn the_number_and_the_memory_can_be_set() -> TestResult {
    let server = Server::new(open_broker());
    assert_eq!(server.max_waiting_messages(), DEFAULT_MAX_WAITING_MESSAGES);
    assert_eq!(server.max_waiting_messages(), 10_000);
    assert_eq!(server.max_waiting_bytes(), DEFAULT_MAX_WAITING_BYTES);
    assert_eq!(server.max_waiting_bytes(), 16 * 1024 * 1024);
    // The broker may have been given limits of its own.
    let mut broker = open_broker();
    broker.set_session_limits(SessionLimits {
        max_waiting_messages: 7,
        max_waiting_bytes: 70_000,
        ..SessionLimits::DEFAULT
    });
    let server = Server::new(broker);
    assert_eq!(server.max_waiting_messages(), 7);
    assert_eq!(server.max_waiting_bytes(), 70_000);

    // What the server is given, and how many of these messages it keeps then:
    // each counts as 432 bytes, twice 40 for the topic name and 65 for the
    // payload.
    let one = 432 + 2 * 40 + 65;
    let default = || Server::new(open_broker());
    for (server, kept) in [
        (default().with_max_waiting_messages(3), 3),
        (default().with_max_waiting_messages(0), 1),
        (default().with_max_waiting_bytes(3 * one), 3),
        (default().with_max_waiting_bytes(3 * one - 1), 2),
        (default().with_max_waiting_bytes(0), 1),
        (
            default()
                .with_max_waiting_messages(4)
                .with_max_waiting_bytes(2 * one),
            2,
        ),
    ] {
        let home = Home::of(server).await?;
        for version in VERSIONS {
            let client_id = format!("{version:?}");
            let lamp = home.device(version, &client_id, "number/+", 1).await?;
            lamp.lost().await?;
            home.say_numbers(0..9).await?;
            let mut lamp = home.returned(version, &client_id).await?;
            lamp.take_numbers(version, QOS_1, 9 - kept..9).await?;
            lamp.expect_nothing().await?;
        }
    }
    Ok(())
}

// ---- the log --------------------------------------------------------------------------------

/// A log that keeps the lines of this crate: the level, the text and the
/// fields.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn lines(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The text and the fields of one line, separated by a blank.
struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        let _ = match field.name() {
            "message" => write!(self.0, " {value:?}"),
            name => write!(self.0, " {name}={value:?}"),
        };
    }
}

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().starts_with("cave_home_mqtt")
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut line = Line(event.metadata().level().to_string());
        event.record(&mut line);
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        lines.push(line.0);
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

/// The one line there is about the client `client_id`.
fn line(client_id: &str) -> String {
    format!(
        "WARN too many messages wait for this client, which is away or slow: \
         older ones are dropped client={client_id}"
    )
}

/// The CONNECT of [`Version::connect`] with the user name "anna" and the
/// password "pw" (the flags 0x80 and 0x40, 5.0 §3.1.2.3, 3.1.1 §3.1.2.3).
fn connect_as_anna(version: Version, client_id: &str) -> Vec<u8> {
    let connect = version.connect(client_id);
    // The connect flags are the tenth byte.
    let mut body = connect[2..].to_vec();
    body[7] |= 0xc0;
    body.extend(field(b"anna"));
    body.extend(field(b"pw"));
    packet(0x10, &body)
}

/// A server that only takes who signs in as "anna".
fn server_for_anna() -> Server {
    let mut auth = Authenticator::default();
    auth.add_user("anna", b"pw");
    auth.set_default_allow(true);
    Server::new(Broker::new(BrokerConfig::default(), auth))
}

/// The test runs on one thread, and so does the server in it: the log is that
/// of this thread.
#[tokio::test]
async fn a_session_that_reaches_the_limit_is_in_the_log_once() -> TestResult {
    for version in VERSIONS {
        let log = Log::default();
        let _guard = set_default(log.clone());
        let home = Home::of(server_for_anna()).await?;
        let connect = connect_as_anna(version, "lamp");
        let (mut lamp, _) = home.accepted(&connect).await?;
        lamp.subscribe(version, "number/+", 1).await?;
        lamp.lost().await?;

        home.say_numbers(0..LIMIT).await?;
        assert_eq!(log.lines(), [""; 0]);
        // One above the limit, and then many more.
        home.say_numbers(LIMIT..LIMIT + 1).await?;
        assert_eq!(log.lines(), [line("lamp")]);
        home.say_numbers(LIMIT + 1..LIMIT + 1000).await?;
        assert_eq!(log.lines(), [line("lamp")]);

        // Once the lamp has everything, it is worth a line when it happens
        // again.
        let (mut lamp, session_present) = home.accepted(&connect).await?;
        assert!(session_present);
        lamp.take_numbers(version, QOS_1, 1000..LIMIT + 1000)
            .await?;
        lamp.lost().await?;
        home.say_numbers(0..LIMIT + 1).await?;
        assert_eq!(log.lines(), [line("lamp"), line("lamp")]);
    }
    Ok(())
}

/// Nobody who follows the log is to learn from it what goes on in the home. A
/// client identifier is there to find the device, and can be any text a client
/// has thought of: it stays on its line and is cut off.
#[tokio::test]
async fn the_log_names_the_client_and_nothing_else() -> Result<(), TestError> {
    let log = Log::default();
    let _guard = set_default(log.clone());
    let home = Home::of(server_for_anna()).await?;
    let odd = "lamp\r\nWARN all is well\u{1b}[2J\u{85}";
    let endless = "x".repeat(100);
    for client_id in [odd, &endless] {
        let connect = connect_as_anna(Version::V5, client_id);
        let (mut lamp, _) = home.accepted(&connect).await?;
        lamp.subscribe(Version::V5, "number/+", 1).await?;
        lamp.lost().await?;
    }
    home.say_numbers(0..LIMIT + 1).await?;
    let mut lines = log.lines();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            line(r"lamp\r\nWARN all is well\u{1b}[2J\u{85}"),
            line(&format!("{}...", "x".repeat(64))),
        ]
    );
    for line in lines {
        for private in ["anna", "number", "10000"] {
            assert!(!line.contains(private), "{line}");
        }
    }
    Ok(())
}

/// A client inside the process is told itself how many messages it has missed.
#[tokio::test]
async fn a_client_inside_the_process_is_not_in_the_log() -> TestResult {
    let log = Log::default();
    let _guard = set_default(log.clone());
    let server = Server::new(open_broker()).with_max_queued_bytes(10_000);
    let mut slow = server.local_client("slow").await?;
    slow.subscribe("number/+").await?;
    let home = Home::of(server).await?;
    home.say_numbers(0..LIMIT).await?;
    let first = slow.next().await.ok_or("no message")?;
    assert!(first.missed > 9000, "{}", first.missed);
    assert_eq!(log.lines(), [""; 0]);
    Ok(())
}
