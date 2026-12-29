// SPDX-License-Identifier: Apache-2.0
//! What is in the log when more messages wait for a device than its session
//! keeps, when there is no room for another retained message, and when a device
//! is not let in.
//!
//! All tests of this process share one log, which is there before the first
//! server is ([`installed`]). Each looks for the lines about its own clients.

use super::retained::RETAINED;
use super::waiting::LIMIT;
use super::{Device, Home, QOS_1, TestResult, VERSIONS, Version, field, open_broker, packet};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::Server;
use cave_home_mqtt::runtime::tls::{acceptor_from_pem, ring_provider};
use std::fmt::{Debug, Write};
use std::net::Ipv4Addr;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use tokio::io::BufReader;
use tokio::net::TcpSocket;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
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
    pub fn lines(&self, text: &str) -> Vec<String> {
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

/// Whoever has typed the password into the device does not see why it stays
/// away. The address says which device it is, and nothing of what was typed is
/// in the line.
#[tokio::test]
async fn a_device_that_is_not_let_in_is_in_the_log_with_its_address() -> TestResult {
    let log = installed();
    let home = Home::of(server_for_anna()).await?;
    for (version, code, last) in [(Version::V311, 0x04, 21), (Version::V5, 0x86, 22)] {
        let address = Ipv4Addr::new(127, 0, 0, last);
        let mut connect = connect_as_anna(version, "porch");
        // The last letter of the password.
        *connect.last_mut().ok_or("no CONNECT")? = b'x';
        let socket = TcpSocket::new_v4()?;
        socket.bind((address, 0).into())?;
        let mut porch = Device(BufReader::new(socket.connect(home.address).await?));
        porch.send(&connect).await?;
        // The code is the fourth byte of the CONNACK.
        let connack = porch.next().await?.ok_or("no answer")?;
        assert_eq!((connack[0], connack[3]), (0x20, code), "{version:?}");
        assert_eq!(porch.next().await?, None);
        let expected = format!(
            "WARN a device at {address} could not sign in to your home: its user name or its \
             password is wrong"
        );
        assert_eq!(log.lines(&address.to_string()), [expected]);
    }
    for private in ["anna", "porch", "px"] {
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

/// The device reports these tyres, each on a topic of its own and to be
/// retained, and the broker has all of it.
async fn report(
    radio: &mut Device,
    version: Version,
    tyres: Range<u32>,
    payload: &str,
) -> TestResult {
    for number in tyres {
        let topic = format!("tyre/{number}");
        let report = version.publish(RETAINED, &topic, None, payload.as_bytes());
        radio.send(&report).await?;
    }
    radio.expect_nothing().await
}

/// The line names the client whose message was the first one without room. It
/// does not come for every message, nor each time one place has been free.
#[tokio::test]
async fn that_there_is_no_room_for_retained_messages_is_in_the_log_once() -> TestResult {
    let log = installed();
    for version in VERSIONS {
        let home = Home::of(Server::new(open_broker()).with_max_retained_messages(4)).await?;
        let client_id = format!("radio-{version:?}");
        let line = || {
            format!(
                "WARN too many retained messages are kept: there was no room for one of this \
                 client, and there is none for new topics until others are removed \
                 client={client_id}"
            )
        };
        let (mut radio, _) = home.accepted(&version.connect(&client_id)).await?;
        report(&mut radio, version, 0..4, "flat").await?;
        assert_eq!(log.lines(&client_id), [""; 0]);
        report(&mut radio, version, 4..100, "flat").await?;
        assert_eq!(log.lines(&client_id), [line()]);
        // One place is free, and taken, and there is none any more.
        report(&mut radio, version, 0..1, "").await?;
        report(&mut radio, version, 4..100, "flat").await?;
        assert_eq!(log.lines(&client_id), [line()]);
        // Half of them are.
        report(&mut radio, version, 1..3, "").await?;
        report(&mut radio, version, 4..100, "flat").await?;
        assert_eq!(log.lines(&client_id), [line(), line()]);
    }
    for private in ["tyre", "flat"] {
        assert_eq!(log.lines(private), [""; 0]);
    }
    Ok(())
}

/// Some devices of the household cannot encrypt, and all others have to.
#[tokio::test]
async fn a_device_that_has_to_encrypt_is_not_let_in_without_and_told_once() -> TestResult {
    let log = installed();
    let server = Arc::new(Server::new(open_broker()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (lamp, other) = (Ipv4Addr::new(127, 0, 9, 1), Ipv4Addr::new(127, 0, 9, 2));
    let serving = server.clone();
    let serving =
        tokio::spawn(async move { serving.serve_tcp_for(listener, |from| from == lamp).await });
    for (from, is_let_in) in [(lamp, true), (other, false), (other, false), (lamp, true)] {
        let socket = TcpSocket::new_v4()?;
        socket.bind((from, 0).into())?;
        let mut device = Device(BufReader::new(socket.connect(address).await?));
        // It may be closed before all of this has been sent.
        let _ = device.send(&Version::V311.connect("lamp")).await;
        assert_eq!(device.next().await?.is_some(), is_let_in, "{from}");
    }
    let lines = log.lines("127.0.9.2");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("without encryption"), "{lines:?}");
    assert_eq!(log.lines("127.0.9.1"), [""; 0]);
    server.stop().await;
    serving.await??;
    Ok(())
}

/// It has the wrong port, and no certificate would help it.
#[tokio::test]
async fn a_device_without_encryption_at_the_encrypted_port_is_told_what_it_lacks() -> TestResult {
    let log = installed();
    let made = rcgen::generate_simple_self_signed(vec!["hub.local".to_owned()])?;
    let acceptor = acceptor_from_pem(&made.cert.pem(), &made.signing_key.serialize_pem())?;
    let server = Arc::new(Server::new(open_broker()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let serving = server.clone();
    let serving = tokio::spawn(async move { serving.serve_tls(listener, acceptor).await });
    for _ in 0..2 {
        let socket = TcpSocket::new_v4()?;
        socket.bind((Ipv4Addr::new(127, 0, 9, 5), 0).into())?;
        let mut device = Device(BufReader::new(socket.connect(address).await?));
        device.send(&Version::V311.connect("lamp")).await?;
        // What it is told is an alert, and no answer of a broker.
        let _ = device.next().await;
    }
    server.stop().await;
    serving.await??;
    let lines = log.lines("127.0.9.5");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("does not encrypt"), "{lines:?}");
    assert!(lines[0].contains("1883"), "{lines:?}");
    assert!(!lines[0].contains("certificate"), "{lines:?}");
    Ok(())
}

/// Without a line nobody learns why a lamp stays away. Each says it once, and again when
/// it has been in meanwhile.
#[tokio::test]
async fn a_device_that_does_not_know_the_certificate_is_in_the_log_once() -> TestResult {
    let log = installed();
    let made = rcgen::generate_simple_self_signed(vec!["hub.local".to_owned()])?;
    let acceptor = acceptor_from_pem(&made.cert.pem(), &made.signing_key.serialize_pem())?;
    let server = Arc::new(Server::new(open_broker()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let serving = server.clone();
    let serving = tokio::spawn(async move { serving.serve_tls(listener, acceptor).await });
    let from = Ipv4Addr::new(127, 0, 9, 3);
    let lines = || log.lines("127.0.9.3").len();
    for (knows_it, expected) in [(false, 1), (false, 1), (true, 1), (false, 2), (false, 2)] {
        let mut roots = RootCertStore::empty();
        if knows_it {
            roots.add(made.cert.der().clone())?;
        }
        let config = ClientConfig::builder_with_provider(ring_provider())
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let socket = TcpSocket::new_v4()?;
        socket.bind((from, 0).into())?;
        let stream = socket.connect(address).await?;
        let connector = TlsConnector::from(Arc::new(config));
        let name = ServerName::try_from("hub.local")?;
        let connected = connector.connect(name, stream).await;
        assert_eq!(connected.is_ok(), knows_it);
        if let Ok(mut stream) = connected {
            tokio::io::AsyncWriteExt::write_all(&mut stream, &Version::V311.connect("lamp"))
                .await?;
            let mut answer = [0; 4];
            tokio::io::AsyncReadExt::read_exact(&mut stream, &mut answer).await?;
        }
        super::within("the line", async {
            while lines() < expected {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert_eq!(lines(), expected, "{:?}", log.lines("127.0.9.3"));
    }
    // Whoever only looks whether the port is open is none.
    for beginning in [&b""[..], b"\x16"] {
        let socket = TcpSocket::new_v4()?;
        socket.bind((Ipv4Addr::new(127, 0, 9, 4), 0).into())?;
        let mut stream = socket.connect(address).await?;
        tokio::io::AsyncWriteExt::write_all(&mut stream, beginning).await?;
    }
    server.stop().await;
    serving.await??;
    assert_eq!(log.lines("127.0.9.4"), [""; 0]);
    Ok(())
}
