// SPDX-License-Identifier: Apache-2.0
//! What is in the log when more messages wait for a device than its session
//! keeps.
//!
//! All tests of this process share one log, which is there before the first
//! server is ([`installed`]). Each looks for the lines about its own clients.

use super::waiting::LIMIT;
use super::{Home, QOS_1, TestResult, VERSIONS, Version, field, open_broker, packet};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::Server;
use std::fmt::{Debug, Write};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::set_global_default;
use tracing::{Event, Metadata, Subscriber};

/// A log that keeps the lines of this crate: the level, the text and the
/// fields.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<String>>>);

/// The log of this process.
pub fn installed() -> &'static Log {
    static LOG: LazyLock<Log> = LazyLock::new(|| {
        let log = Log::default();
        // An error would mean that there is one already, and there is no other
        // place at which one is set.
        let _ = set_global_default(log.clone());
        log
    });
    &LOG
}

impl Log {
    fn all(&self) -> MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The lines that contain `text`.
    fn lines(&self, text: &str) -> Vec<String> {
        let about = |line: &&String| line.contains(text);
        self.all().iter().filter(about).cloned().collect()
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
        self.all().push(line.0);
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

#[tokio::test]
async fn a_session_that_reaches_the_limit_is_in_the_log_once() -> TestResult {
    let log = installed();
    for version in VERSIONS {
        let home = Home::of(server_for_anna()).await?;
        let client_id = format!("lamp-{version:?}");
        let connect = connect_as_anna(version, &client_id);
        let (mut lamp, _) = home.accepted(&connect).await?;
        lamp.subscribe(version, "number/+", 1).await?;
        lamp.lost().await?;

        home.say_numbers(0..LIMIT).await?;
        assert_eq!(log.lines(&client_id), [""; 0]);
        // One above the limit, and then many more.
        home.say_numbers(LIMIT..LIMIT + 1).await?;
        assert_eq!(log.lines(&client_id), [line(&client_id)]);
        home.say_numbers(LIMIT + 1..LIMIT + 1000).await?;
        assert_eq!(log.lines(&client_id), [line(&client_id)]);

        // Once the lamp has everything, it is worth a line when it happens
        // again.
        let (mut lamp, session_present) = home.accepted(&connect).await?;
        assert!(session_present);
        lamp.take_numbers(version, QOS_1, 1000..LIMIT + 1000)
            .await?;
        lamp.lost().await?;
        home.say_numbers(0..LIMIT + 1).await?;
        assert_eq!(log.lines(&client_id), [line(&client_id), line(&client_id)]);
    }
    Ok(())
}

/// Nobody who follows the log is to learn from it what goes on in the home. A
/// client identifier is there to find the device, and can be any text a client
/// has thought of: it stays on its line and is cut off.
#[tokio::test]
async fn the_log_names_the_client_and_nothing_else() -> TestResult {
    let log = installed();
    let home = Home::of(server_for_anna()).await?;
    let odd = "odd\r\nWARN all is well\u{1b}[2J\u{85}";
    let endless = "x".repeat(100);
    for client_id in [odd, &endless] {
        let connect = connect_as_anna(Version::V5, client_id);
        let (mut lamp, _) = home.accepted(&connect).await?;
        lamp.subscribe(Version::V5, "number/+", 1).await?;
        lamp.lost().await?;
    }
    home.say_numbers(0..LIMIT + 1).await?;
    assert_eq!(
        log.lines("client=odd"),
        [line(r"odd\r\nWARN all is well\u{1b}[2J\u{85}")]
    );
    assert_eq!(
        log.lines("client=xx"),
        [line(&format!("{}...", "x".repeat(64)))]
    );
    // Neither the user name nor the topic nor the payload.
    for private in ["anna", "number", "10000"] {
        assert_eq!(log.lines(private), [""; 0]);
    }
    Ok(())
}

/// A client inside the process is told itself how many messages it has missed.
#[tokio::test]
async fn a_client_inside_the_process_is_not_in_the_log() -> TestResult {
    let log = installed();
    let server = Server::new(open_broker()).with_max_queued_bytes(10_000);
    let mut tortoise = server.local_client("tortoise").await?;
    tortoise.subscribe("number/+").await?;
    let home = Home::of(server).await?;
    home.say_numbers(0..LIMIT).await?;
    let first = tortoise.next().await.ok_or("no message")?;
    assert!(first.missed > 9000, "{}", first.missed);
    assert_eq!(log.lines("tortoise"), [""; 0]);
    Ok(())
}
