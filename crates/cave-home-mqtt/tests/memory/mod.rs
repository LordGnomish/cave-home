//! What the `runtime_memory_*` tests of decoded packets share.
//!
//! Each of those tests sends one kind of packet, as large as the listener
//! reads it (the default maximum packet size, 8 MiB), made of the smallest
//! thing that packet can repeat, and measures by how much the peak resident
//! memory of the process grows while the broker deals with it. The broker
//! has to hold the frame; what it decodes from the frame has to stay small
//! next to it, however often the unit repeats. The peak may therefore grow
//! by about the size of the frame, not by a multiple of it.
//!
//! `/proc/self/status` tells the peak ("high water mark", `VmHWM`). It never
//! goes down, so every scenario is a test binary of its own, with nothing
//! else in it.

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::{DEFAULT_MAX_PACKET_SIZE, Server};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
const WAIT: Duration = Duration::from_secs(60);

/// The size of the packet of the round that comes first and is not measured:
/// what the listener and the runtime set up once is not what is measured.
const WARM_UP: usize = 64 * 1024;

/// How many connections send the large packet, one after the other.
const ROUNDS: usize = 2;

/// By how much the peak resident memory may grow while they are served:
/// twice the size of the packet. The broker holds the frame once; the other
/// half is room for the allocator and for what the frame is decoded into.
const ALLOWED_GROWTH_KIB: u64 = 16 * 1024;

/// One kind of packet, made of a unit that repeats.
pub struct Scenario {
    /// What the connection sends first and waits for the answer to: the
    /// CONNECT of a client, or nothing when the packet is itself a CONNECT.
    pub prelude: Vec<u8>,
    /// The first header byte of the packet.
    pub first: u8,
    /// The body of the packet up to the units.
    pub head: Vec<u8>,
    /// Whether the units are a property block, which begins with its length
    /// (5.0 §2.2.2.1), or stand in the packet as they are.
    pub property_block: bool,
    /// What the packet repeats.
    pub unit: &'static [u8],
    /// The body of the packet after the units.
    pub tail: Vec<u8>,
}

/// A Variable Byte Integer (5.0 §1.5.5, 3.1.1 §2.2.3): seven bits a byte,
/// least significant group first.
fn variable_byte_integer(value: usize) -> Result<Vec<u8>, TestError> {
    let mut out = Vec::new();
    let mut left = value;
    loop {
        let digit = u8::try_from(left % 128)?;
        left /= 128;
        out.push(if left > 0 { digit | 0x80 } else { digit });
        if left == 0 {
            return Ok(out);
        }
    }
}

impl Scenario {
    /// The packet with as many units as fit into `size` bytes.
    fn packet(&self, size: usize) -> Result<Vec<u8>, TestError> {
        // The fixed header and the Property Length take at most five and
        // four bytes.
        let fixed = 9 + self.head.len() + self.tail.len();
        let units = size.checked_sub(fixed).ok_or("no room for a unit")? / self.unit.len();
        let repeated = units * self.unit.len();
        let length = if self.property_block {
            variable_byte_integer(repeated)?
        } else {
            Vec::new()
        };
        let remaining = self.head.len() + length.len() + repeated + self.tail.len();
        let mut out = Vec::with_capacity(size);
        out.push(self.first);
        out.extend(variable_byte_integer(remaining)?);
        out.extend_from_slice(&self.head);
        out.extend(length);
        for _ in 0..units {
            out.extend_from_slice(self.unit);
        }
        out.extend_from_slice(&self.tail);
        assert!(out.len() <= size && out.len() + self.unit.len() + 8 > size);
        Ok(out)
    }

    /// Serve the packet of this scenario at the default maximum packet size
    /// and check that the peak resident memory of the process stays within
    /// [`ALLOWED_GROWTH_KIB`] of what it was before.
    ///
    /// Whatever the broker answers is read and not looked at: this is about
    /// memory. What a client is sent is pinned in `runtime_connections.rs`.
    pub async fn stays_within_the_allowed_growth(&self) -> TestResult {
        let mut auth = Authenticator::default();
        auth.set_anonymous(true);
        auth.set_default_allow(true);
        let server = Server::new(Broker::new(BrokerConfig::default(), auth));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let broker = listener.local_addr()?;
        tokio::spawn(async move {
            let _ = server.serve_tcp(listener).await;
        });

        self.round(broker, &self.packet(WARM_UP)?).await?;
        // The packet is built before the first measurement: the client's
        // copy of it is not what is measured either.
        let packet = self.packet(usize::try_from(DEFAULT_MAX_PACKET_SIZE)?)?;
        let before = peak_resident_kib()?;
        for _ in 0..ROUNDS {
            self.round(broker, &packet).await?;
        }
        let after = peak_resident_kib()?;
        let growth = after.saturating_sub(before);
        println!(
            "a packet of {} bytes: the peak resident memory grew by {growth} KiB",
            packet.len()
        );
        assert!(
            growth <= ALLOWED_GROWTH_KIB,
            "the peak resident memory grew by {growth} KiB (from {before} to {after}) for a \
             packet of {} bytes",
            packet.len()
        );
        Ok(())
    }

    /// One connection: the prelude and its answer, the packet, and then
    /// everything the broker sends until it has closed the connection. By
    /// then it has dealt with the packet.
    async fn round(&self, broker: SocketAddr, packet: &[u8]) -> TestResult {
        let mut stream = TcpStream::connect(broker).await?;
        if !self.prelude.is_empty() {
            stream.write_all(&self.prelude).await?;
            // The CONNACK: a fixed header of two bytes, then flags and the
            // code that accepts the connection (0x00 in 5.0 §3.2.2.2 and in
            // 3.1.1 §3.2.2.3), in 5.0 followed by properties.
            let mut header = [0_u8; 2];
            timeout(WAIT, stream.read_exact(&mut header)).await??;
            let mut rest = vec![0_u8; usize::from(header[1])];
            timeout(WAIT, stream.read_exact(&mut rest)).await??;
            assert_eq!((header[0], rest.get(1)), (0x20, Some(&0x00)));
        }
        stream.write_all(packet).await?;
        let _ = stream.shutdown().await;
        let mut answer = Vec::new();
        let _ = timeout(WAIT, stream.read_to_end(&mut answer)).await?;
        Ok(())
    }
}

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
