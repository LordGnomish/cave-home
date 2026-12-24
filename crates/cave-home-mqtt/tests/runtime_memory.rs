//! How much memory a connection can make the listeners take before it has
//! sent a CONNECT: what follows from the bytes it sent, not what its headers
//! announce. Compiled only with `--features runtime`, and on Linux, where
//! `/proc/self/status` tells the peak resident memory of the process; the
//! test has this binary to itself, so that nothing else moves that figure.
//!
//! Each connection announces a packet of 64 MiB — the maximum packet size
//! the server is given here, so the packet is not refused — in an MQTT fixed
//! header (§2.1.4) or in a WebSocket frame header (RFC 6455 §5.2), sends
//! 1000 bytes of it and ends. A listener that set memory aside for what was
//! announced would raise the peak by 64 MiB; the test allows 16 MiB for all
//! the connections together.
#![cfg(all(feature = "runtime", target_os = "linux"))]

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::Server;
use cave_home_mqtt::runtime::tls::{acceptor_from_pem, ring_provider};
use futures_util::{SinkExt, StreamExt};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_tungstenite::tungstenite::Message;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(30);

/// The maximum packet size of the server, and the size every connection
/// announces: 64 MiB.
const ANNOUNCED: u32 = 64 * 1024 * 1024;

/// How many bytes of the announced body a connection sends.
const SENT: usize = 1000;

/// How many connections of each kind are measured.
const ROUNDS: usize = 4;

/// By how much the peak resident memory may grow while they are served.
const ALLOWED_GROWTH_KIB: u64 = 16 * 1024;

/// The peak resident set size of this process ("high water mark") in KiB.
fn peak_resident_kib() -> Result<u64, TestError> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let line = status
        .lines()
        .find(|line| line.starts_with("VmHWM:"))
        .ok_or("/proc/self/status has no VmHWM line")?;
    let kib = line
        .split_whitespace()
        .nth(1)
        .ok_or("VmHWM without a value")?;
    Ok(kib.parse()?)
}

/// The listeners of one server, and what a client needs to reach them.
struct Listeners {
    tcp: SocketAddr,
    tls: SocketAddr,
    ws: SocketAddr,
    connector: TlsConnector,
}

async fn listeners() -> Result<Listeners, TestError> {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
    let acceptor = acceptor_from_pem(&cert.cert.pem(), &cert.signing_key.serialize_pem())?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(cert.cert.der().to_vec()))?;
    let config = ClientConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();

    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let tls = TcpListener::bind("127.0.0.1:0").await?;
    let ws = TcpListener::bind("127.0.0.1:0").await?;
    let listeners = Listeners {
        tcp: tcp.local_addr()?,
        tls: tls.local_addr()?,
        ws: ws.local_addr()?,
        connector: TlsConnector::from(Arc::new(config)),
    };
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    let broker = Broker::new(BrokerConfig::default(), auth);
    let server = Arc::new(Server::new(broker).with_max_packet_size(ANNOUNCED));
    let (for_tls, for_ws) = (server.clone(), server.clone());
    tokio::spawn(async move {
        let _ = server.serve_tcp(tcp).await;
    });
    tokio::spawn(async move {
        let _ = for_tls.serve_tls(tls, acceptor).await;
    });
    tokio::spawn(async move {
        let _ = for_ws.serve_ws(ws).await;
    });
    Ok(listeners)
}

/// Wait for the broker to end the connection. By then it has dealt with
/// everything the connection sent before its own end.
async fn ended<R: AsyncRead + Unpin>(stream: &mut R) -> TestResult {
    let mut rest = Vec::new();
    let _ = timeout(WAIT, stream.read_to_end(&mut rest)).await?;
    Ok(())
}

/// The fixed header of a PUBLISH of `announced` bytes in all, and the first
/// `SENT` bytes of its body.
fn opening(announced: u32) -> Result<Vec<u8>, TestError> {
    let mut out = vec![0x30];
    // Four bytes of Remaining Length (§1.5.5): seven bits each, least
    // significant group first.
    let mut left = announced - 5;
    for _ in 0..3 {
        out.push(u8::try_from(left % 128)? | 0x80);
        left /= 128;
    }
    out.push(u8::try_from(left)?);
    out.resize(out.len() + SENT, 0x5a);
    Ok(out)
}

/// One connection of each kind: the opening on the TCP listener, on the TLS
/// listener, in a binary message on the WebSocket listener, and a WebSocket
/// frame header that announces a payload of `announced` bytes.
async fn round(broker: &Listeners, announced: u32) -> TestResult {
    let opening = opening(announced)?;

    let mut tcp = TcpStream::connect(broker.tcp).await?;
    tcp.write_all(&opening).await?;
    tcp.shutdown().await?;
    ended(&mut tcp).await?;

    let tcp = TcpStream::connect(broker.tls).await?;
    let name = ServerName::try_from("localhost")?;
    let mut tls = broker.connector.connect(name, tcp).await?;
    tls.write_all(&opening).await?;
    tls.shutdown().await?;
    ended(&mut tls).await?;

    let tcp = TcpStream::connect(broker.ws).await?;
    let url = format!("ws://{}/mqtt", broker.ws);
    let (mut ws, _response) = tokio_tungstenite::client_async(url, tcp).await?;
    ws.send(Message::Binary(opening.into())).await?;
    ws.close(None).await?;
    while let Some(Ok(_)) = timeout(WAIT, ws.next()).await? {}

    let mut raw = TcpStream::connect(broker.ws).await?;
    let upgrade = format!(
        "GET /mqtt HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        broker.ws
    );
    raw.write_all(upgrade.as_bytes()).await?;
    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n") {
        response.push(timeout(WAIT, raw.read_u8()).await??);
    }
    assert!(response.starts_with(b"HTTP/1.1 101"), "{response:02x?}");
    // A final binary frame, masked, with a 64-bit payload length; the
    // masking key; the beginning of the payload.
    let mut frame = vec![0x82, 0xff];
    frame.extend_from_slice(&u64::from(announced).to_be_bytes());
    frame.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    frame.resize(frame.len() + SENT, 0x5a);
    raw.write_all(&frame).await?;
    raw.shutdown().await?;
    ended(&mut raw).await
}

#[tokio::test]
async fn a_connection_takes_memory_for_what_it_sent_not_for_what_it_announced() -> TestResult {
    let broker = listeners().await?;
    // One round first, announcing a sixteenth of the size: what the
    // listeners and the TLS and WebSocket libraries set up once is not what
    // is measured.
    round(&broker, ANNOUNCED / 16).await?;
    let before = peak_resident_kib()?;
    for _ in 0..ROUNDS {
        round(&broker, ANNOUNCED).await?;
    }
    let after = peak_resident_kib()?;
    let growth = after.saturating_sub(before);
    assert!(
        growth <= ALLOWED_GROWTH_KIB,
        "the peak resident memory grew by {growth} KiB (from {before} to {after})"
    );
    Ok(())
}
