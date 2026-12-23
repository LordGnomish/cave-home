// SPDX-License-Identifier: Apache-2.0
// CLEAN-ROOM: Zigbee 3.0 spec + zigbee-herdsman API doc reference only; Z2M source NOT consulted
//! Transport abstraction.
//!
//! A Zigbee coordinator is reached either over a local USB-UART
//! (Sonoff ZBDongle-E, `ConBee` II) or over a TCP socket (SMLIGHT
//! SLZB-06 in network mode; also `ESPHome` `zigbee_*` gateway boards).
//! This module abstracts both behind a single async byte-stream trait
//! so the EZSP / deCONZ layers above don't care.
//!
//! Phase 1 ships:
//! - [`Transport`]      — async byte-stream trait (read / write / flush).
//! - [`MemoryTransport`] — in-memory loopback for tests + admin tooling.
//! - [`TcpTransport`]    — TCP/IP transport (works for SLZB-06 network mode).
//!
//! The two real ones are lines of [`crate::ezsp::port`], which sets the serial
//! port up. [`crate::ezsp::ncp`] uses those lines directly and not this trait.

use std::sync::Arc;

use async_trait::async_trait;
use bytes::BytesMut;
use parking_lot::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::Mutex as AsyncMutex;

use crate::error::{Result, ZigbeeError};
use crate::ezsp::port::{Line, Port};

/// Asynchronous byte-stream transport to a Zigbee coordinator.
///
/// Implementations must be cheap to clone / share by `Arc` and must
/// serialise concurrent writers (since EZSP / deCONZ framing is
/// byte-stream oriented).
#[async_trait]
pub trait Transport: Send + Sync {
    /// Write all bytes — must be atomic with respect to other writers.
    async fn write_all(&self, bytes: &[u8]) -> Result<()>;

    /// Read up to `buf.len()` bytes. Returns the number actually read
    /// (which may be 0 only on EOF / closed transport).
    async fn read(&self, buf: &mut [u8]) -> Result<usize>;

    /// Flush any pending write buffers.
    async fn flush(&self) -> Result<()>;

    /// Best-effort identifier (e.g. `/dev/ttyACM0`, `tcp://1.2.3.4:6638`).
    fn name(&self) -> &str;
}

// ---------------------------------------------------------------------------
// MemoryTransport — in-memory loopback for tests
// ---------------------------------------------------------------------------

/// In-memory loopback transport.
///
/// `write_all` appends to an outbound buffer; the test harness consumes
/// it via [`MemoryTransport::take_written`]. `read` is fed by
/// [`MemoryTransport::push_to_read`].
#[derive(Clone)]
pub struct MemoryTransport {
    name: String,
    written: Arc<Mutex<BytesMut>>,
    to_read: Arc<Mutex<BytesMut>>,
}

impl MemoryTransport {
    /// Create a new loopback transport tagged with `name`.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            written: Arc::new(Mutex::new(BytesMut::new())),
            to_read: Arc::new(Mutex::new(BytesMut::new())),
        }
    }

    /// Drain every byte written so far.
    #[must_use]
    pub fn take_written(&self) -> Vec<u8> {
        self.written.lock().split().to_vec()
    }

    /// Push bytes that will be returned by subsequent `read` calls.
    pub fn push_to_read(&self, bytes: &[u8]) {
        self.to_read.lock().extend_from_slice(bytes);
    }
}

#[async_trait]
impl Transport for MemoryTransport {
    async fn write_all(&self, bytes: &[u8]) -> Result<()> {
        self.written.lock().extend_from_slice(bytes);
        Ok(())
    }

    async fn read(&self, buf: &mut [u8]) -> Result<usize> {
        let mut guard = self.to_read.lock();
        let n = guard.len().min(buf.len());
        if n == 0 {
            return Ok(0);
        }
        let chunk = guard.split_to(n);
        drop(guard);
        buf[..n].copy_from_slice(&chunk);
        Ok(n)
    }

    async fn flush(&self) -> Result<()> {
        Ok(())
    }

    fn name(&self) -> &str {
        &self.name
    }
}

// ---------------------------------------------------------------------------
// TcpTransport — IP socket transport (SLZB-06 network mode)
// ---------------------------------------------------------------------------

/// TCP transport for network-mode coordinators (e.g. SLZB-06).
pub struct TcpTransport(Duplex);

impl TcpTransport {
    /// Connect to `host:port` and return a ready transport.
    ///
    /// # Errors
    /// Returns [`ZigbeeError::Transport`] if the connect fails.
    pub async fn connect(host: &str, port: u16) -> Result<Self> {
        let address = format!("{host}:{port}");
        let name = format!("tcp://{address}");
        Duplex::open(&Port::Network { address }, name)
            .await
            .map(Self)
    }
}

/// UART transport over a serial port (e.g. `/dev/ttyACM0`), at the speed and
/// with the settings of [`Port::Serial`].
pub struct UartTransport(Duplex);

impl UartTransport {
    /// Open `path` (e.g. `/dev/ttyACM0`) as a UART transport.
    ///
    /// # Errors
    /// Returns [`ZigbeeError::Transport`] if open fails.
    pub async fn open(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let port = Port::Serial {
            path: path.as_ref().to_owned(),
            flow_control: false,
        };
        let name = port.to_string();
        Duplex::open(&port, name).await.map(Self)
    }
}

/// A line whose two directions do not wait for each other: whoever reads is
/// waiting nearly all the time.
struct Duplex {
    name: String,
    reader: AsyncMutex<ReadHalf<Box<dyn Line>>>,
    writer: AsyncMutex<WriteHalf<Box<dyn Line>>>,
}

impl Duplex {
    async fn open(port: &Port, name: String) -> Result<Self> {
        let line = port
            .open()
            .await
            .map_err(|e| ZigbeeError::Transport(format!("open {name}: {e}")))?;
        let (reader, writer) = tokio::io::split(line);
        Ok(Self {
            name,
            reader: AsyncMutex::new(reader),
            writer: AsyncMutex::new(writer),
        })
    }

    fn error(&self, error: &std::io::Error) -> ZigbeeError {
        ZigbeeError::Transport(format!("{}: {error}", self.name))
    }
}

#[async_trait]
impl Transport for Duplex {
    async fn write_all(&self, bytes: &[u8]) -> Result<()> {
        let written = self.writer.lock().await.write_all(bytes).await;
        written.map_err(|e| self.error(&e))
    }

    async fn read(&self, buf: &mut [u8]) -> Result<usize> {
        let read = self.reader.lock().await.read(buf).await;
        read.map_err(|e| self.error(&e))
    }

    async fn flush(&self) -> Result<()> {
        let flushed = self.writer.lock().await.flush().await;
        flushed.map_err(|e| self.error(&e))
    }

    fn name(&self) -> &str {
        &self.name
    }
}

#[async_trait]
impl Transport for TcpTransport {
    async fn write_all(&self, bytes: &[u8]) -> Result<()> {
        self.0.write_all(bytes).await
    }

    async fn read(&self, buf: &mut [u8]) -> Result<usize> {
        self.0.read(buf).await
    }

    async fn flush(&self) -> Result<()> {
        self.0.flush().await
    }

    fn name(&self) -> &str {
        self.0.name()
    }
}

#[async_trait]
impl Transport for UartTransport {
    async fn write_all(&self, bytes: &[u8]) -> Result<()> {
        self.0.write_all(bytes).await
    }

    async fn read(&self, buf: &mut [u8]) -> Result<usize> {
        self.0.read(buf).await
    }

    async fn flush(&self) -> Result<()> {
        self.0.flush().await
    }

    fn name(&self) -> &str {
        self.0.name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    #[tokio::test]
    async fn memory_loopback_round_trips() -> TestResult {
        let t = MemoryTransport::new("loop");
        t.write_all(b"hello").await?;
        assert_eq!(t.take_written(), b"hello");

        t.push_to_read(b"world");
        let mut buf = [0u8; 16];
        let n = t.read(&mut buf).await?;
        assert_eq!(&buf[..n], b"world");
        Ok(())
    }

    #[tokio::test]
    async fn memory_read_hands_out_at_most_the_buffer_length() -> TestResult {
        let t = MemoryTransport::new("loop");
        t.push_to_read(&[1, 2, 3, 4, 5]);
        let mut small = [0u8; 3];
        assert_eq!(t.read(&mut small).await?, 3);
        assert_eq!(small, [1, 2, 3]);
        let mut large = [0u8; 8];
        assert_eq!(t.read(&mut large).await?, 2);
        assert_eq!(large, [4, 5, 0, 0, 0, 0, 0, 0]);
        assert_eq!(t.read(&mut large).await?, 0);
        Ok(())
    }

    #[tokio::test]
    async fn memory_read_on_empty_returns_zero() -> TestResult {
        let t = MemoryTransport::new("loop");
        let mut buf = [0u8; 4];
        let n = t.read(&mut buf).await?;
        assert_eq!(n, 0);
        Ok(())
    }

    #[tokio::test]
    async fn memory_write_take_is_drained() -> TestResult {
        let t = MemoryTransport::new("loop");
        t.write_all(b"abc").await?;
        assert_eq!(t.take_written(), b"abc");
        // Second take returns empty.
        assert_eq!(t.take_written(), [] as [u8; 0]);
        Ok(())
    }

    #[tokio::test]
    async fn memory_name_is_preserved() {
        let t = MemoryTransport::new("the-name");
        assert_eq!(t.name(), "the-name");
    }
}
