// SPDX-License-Identifier: Apache-2.0
//! What the `runtime_memory_session*` tests share.
//!
//! In each of them a client inside the process publishes many messages at
//! `QoS` 1, and devices do not acknowledge them: one is silent, others are
//! away. What the broker keeps for them has limits, on the memory the
//! messages take. The tests measure by how much the peak resident memory of
//! the process grows meanwhile. It may grow by about the limit, and not with the
//! number of messages.
//!
//! `/proc/self/status` tells the peak ("high water mark", `VmHWM`). It never
//! goes down, so every scenario is a test binary of its own, with nothing else
//! in it.

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::{LocalClient, Server};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(60);

/// A broker that anyone may use, with the default settings.
pub fn server() -> Server {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    Server::new(Broker::new(BrokerConfig::default(), auth))
}

/// A server on a port of the loopback interface, and the client inside its
/// process that publishes.
pub struct Home {
    address: SocketAddr,
    pub hub: LocalClient,
}

impl Home {
    pub async fn of(server: Server) -> Result<Self, TestError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let hub = server.local_client("hub").await?;
        tokio::spawn(async move { server.serve_tcp(listener).await });
        Ok(Self { address, hub })
    }

    /// The 5.0 device with this number connects, with Clean Start 0 and a
    /// Session Expiry Interval of an hour, property 0x11 (§3.1).
    pub async fn connect(&self, number: u16) -> Result<TcpStream, TestError> {
        let mut device = TcpStream::connect(self.address).await?;
        let connect = [
            &[0x10, 0x17, 0x00, 0x04][..],
            b"MQTT",
            &[0x05, 0x00, 0x00, 0x00, 0x05, 0x11, 0x00, 0x00, 0x0e, 0x10],
            &[0x00, 0x05],
            format!("{number:05}").as_bytes(),
        ]
        .concat();
        device.write_all(&connect).await?;
        // The CONNACK has its Reason Code in the second byte (§3.2.2.2).
        let connack = answer(&mut device).await?;
        assert_eq!((connack.0, connack.1[1]), (0x20, 0x00));
        Ok(device)
    }

    /// It connects for the first time and subscribes to "sensor/#" at `QoS` 1
    /// (§3.8). From then on it is silent.
    pub async fn device(&self, number: u16) -> Result<TcpStream, TestError> {
        let mut device = self.connect(number).await?;
        let subscribe = [
            &[0x82, 0x0e, 0x00, 0x01, 0x00, 0x00, 0x08][..],
            b"sensor/#",
            &[0x01],
        ]
        .concat();
        device.write_all(&subscribe).await?;
        // The SUBACK (§3.9): the packet identifier, no properties, QoS 1.
        assert_eq!(
            answer(&mut device).await?,
            (0x90, vec![0x00, 0x01, 0x00, 0x01])
        );
        Ok(device)
    }
}

/// The next packet of the broker, which is a short one: its first header byte
/// and its body.
async fn answer(device: &mut TcpStream) -> Result<(u8, Vec<u8>), TestError> {
    let mut header = [0_u8; 2];
    timeout(WAIT, device.read_exact(&mut header)).await??;
    let mut body = vec![0_u8; usize::from(header[1])];
    timeout(WAIT, device.read_exact(&mut body)).await??;
    Ok((header[0], body))
}

/// The connection of `device` ends without a DISCONNECT, and the broker has
/// noticed: it closes its side.
pub async fn lost(mut device: TcpStream) -> TestResult {
    device.shutdown().await?;
    let mut rest = Vec::new();
    timeout(WAIT, device.read_to_end(&mut rest)).await??;
    Ok(())
}

/// The peak resident set size of this process in KiB.
pub fn peak_resident_kib() -> Result<usize, TestError> {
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

/// Check that the peak resident memory of the process is now no more than
/// `allowed_kib` above `before_kib`; `what` names what happened in between.
pub fn grew_by_at_most(allowed_kib: usize, before_kib: usize, what: &str) -> TestResult {
    let growth = peak_resident_kib()?.saturating_sub(before_kib);
    println!("{what}: the peak resident memory grew by {growth} KiB");
    assert!(
        growth <= allowed_kib,
        "{what}: the peak resident memory grew by {growth} KiB, more than {allowed_kib} KiB"
    );
    Ok(())
}
