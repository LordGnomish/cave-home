// SPDX-License-Identifier: Apache-2.0
//! The line to a stick: a serial port, or a socket of a stick that is
//! somewhere on the network and passes on what a serial port would.
//!
//! Zigbee and Z-Wave sticks both have such a line, at the same speed.

use std::fmt;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags};
use rustix::fs::{FlockOperation, Mode, OFlags};
use rustix::io::Errno;
use rustix::termios::{ControlModes, InputModes, OptionalActions, QueueSelector};
use tokio::io::{
    AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf,
};
use tokio::net::TcpStream;
use tokio::runtime::Handle;

/// `BAUD_RATE` of the UART gateway reference, "Configuration Parameters". The
/// firmware that comes with the usual Zigbee sticks has it too, and Z-Wave
/// sticks have it by the Serial API guide of Silicon Labs, "Communication
/// Channel Settings".
const SPEED: u32 = 115_200;

/// How much may be on its way between a serial port and its reader.
const ON_THE_WAY: usize = 4096;

/// How long a stick on the network may take to answer the call.
const CONNECT: Duration = Duration::from_secs(10);

/// Where the stick is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Port {
    /// A serial port of this computer, `/dev/serial/by-id/…` say.
    Serial {
        path: PathBuf,
        /// Whether the stick stops the hub by its RTS line. The usual sticks
        /// do not have that line connected.
        flow_control: bool,
    },
    /// A stick on the network, by name or address and port.
    Network { address: String },
}

impl Port {
    /// The port at `text`: `tcp://` or `socket://` and an address, or else a
    /// path.
    #[must_use]
    pub fn from_text(text: &str) -> Self {
        let address = text
            .strip_prefix("tcp://")
            .or_else(|| text.strip_prefix("socket://"));
        address.map_or_else(
            || Self::Serial {
                path: PathBuf::from(text),
                flow_control: false,
            },
            |address| Self::Network {
                address: address.trim_end_matches('/').to_owned(),
            },
        )
    }

    /// Open the line.
    ///
    /// # Errors
    /// There is no such port, or nobody answers at the address.
    pub async fn open(&self) -> io::Result<Box<dyn Line>> {
        match self {
            Self::Serial { path, flow_control } => Ok(Box::new(open_serial(path, *flow_control)?)),
            Self::Network { address } => {
                let stream = tokio::time::timeout(CONNECT, TcpStream::connect(address))
                    .await
                    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
                stream.set_nodelay(true)?;
                Ok(Box::new(stream))
            }
        }
    }
}

impl fmt::Display for Port {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Serial { path, .. } => write!(f, "{}", path.display()),
            Self::Network { address } => write!(f, "{address}"),
        }
    }
}

/// Bytes in both directions.
pub trait Line: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Line for T {}

/// Open the serial port at `path` for this program alone, for eight bits
/// without parity at 115200 baud, and forget what has arrived on it before.
///
/// Two threads carry the bytes between the port and the line that is
/// returned: one for each direction, because a serial port cannot be handed to
/// the runtime without `unsafe`. They end with the line, and the line ends
/// when the stick is pulled out.
fn open_serial(path: &Path, flow_control: bool) -> io::Result<DuplexStream> {
    // `NONBLOCK` also means not to wait for a modem at the other end.
    let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let port = rustix::fs::open(path, flags, Mode::empty())?;
    // The lock first: who does not get it leaves the port as it is. It keeps
    // out programs that ask for it, and the other one all that may not do
    // everything. Both last until both threads are done with the port.
    rustix::fs::flock(&port, FlockOperation::NonBlockingLockExclusive)?;
    let port = Exclusive(port);
    rustix::termios::ioctl_tiocexcl(&port.0)?;
    let mut settings = rustix::termios::tcgetattr(&port.0)?;
    settings.make_raw();
    settings.set_speed(SPEED)?;
    settings.control_modes |= ControlModes::CREAD | ControlModes::CLOCAL;
    settings
        .control_modes
        .set(ControlModes::CRTSCTS, flow_control);
    settings.control_modes &= !ControlModes::CSTOPB;
    settings.input_modes &= !(InputModes::IXON | InputModes::IXOFF | InputModes::IXANY);
    rustix::termios::tcsetattr(&port.0, OptionalActions::Now, &settings)?;
    rustix::termios::tcflush(&port.0, QueueSelector::IOFlush)?;

    let (line, threads) = tokio::io::duplex(ON_THE_WAY);
    let (to_port, from_port) = tokio::io::split(threads);
    let runtime = Handle::try_current().map_err(io::Error::other)?;
    let port = Arc::new(port);
    // Each thread holds one end, so each notices at once that the other has
    // ended.
    let (reader_end, writer_end) = UnixStream::pair()?;
    let (reader, writer) = (port.clone(), port);
    let reader_runtime = runtime.clone();
    std::thread::Builder::new()
        .name("stick-read".to_owned())
        .spawn(move || {
            let mut from_port = from_port;
            // Either way the line ends, which is all there is to say.
            let _ = read_port(&reader.0, &mut from_port, &reader_runtime, &reader_end);
            let _ = reader_runtime.block_on(from_port.shutdown());
        })?;
    std::thread::Builder::new()
        .name("stick-write".to_owned())
        .spawn(move || {
            let _ = write_port(&writer.0, to_port, &runtime, &writer_end);
        })?;
    Ok(line)
}

/// A serial port nobody else can open. That is a property of the port and not
/// of who has it open, and may last longer: so it is taken back at the end.
struct Exclusive(OwnedFd);

impl Drop for Exclusive {
    fn drop(&mut self) {
        // The only error is that the port has been pulled out.
        let _ = rustix::termios::ioctl_tiocnxcl(&self.0);
    }
}

/// Wait until the port is ready for `what`, or the thread at the other end of
/// `other` has ended.
fn wait(port: &OwnedFd, what: PollFlags, other: &UnixStream) -> io::Result<()> {
    loop {
        let mut both = [
            PollFd::new(port, what),
            PollFd::new(other, PollFlags::empty()),
        ];
        match rustix::event::poll(&mut both, None) {
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
            Ok(_) if !both[1].revents().is_empty() => break,
            Ok(_) if both[0].revents().contains(what) => return Ok(()),
            // It has been pulled out.
            Ok(_) => break,
        }
    }
    Err(io::ErrorKind::BrokenPipe.into())
}

fn read_port(
    port: &OwnedFd,
    line: &mut WriteHalf<DuplexStream>,
    runtime: &Handle,
    other: &UnixStream,
) -> io::Result<()> {
    let mut buffer = [0_u8; 1024];
    loop {
        wait(port, PollFlags::IN, other)?;
        match rustix::io::read(port, &mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => runtime.block_on(line.write_all(&buffer[..count]))?,
            Err(Errno::AGAIN | Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn write_port(
    port: &OwnedFd,
    mut line: ReadHalf<DuplexStream>,
    runtime: &Handle,
    other: &UnixStream,
) -> io::Result<()> {
    let mut buffer = [0_u8; 1024];
    loop {
        let count = runtime.block_on(line.read(&mut buffer))?;
        if count == 0 {
            return Ok(());
        }
        let mut rest = &buffer[..count];
        while !rest.is_empty() {
            wait(port, PollFlags::OUT, other)?;
            match rustix::io::write(port, rest) {
                Ok(written) => rest = &rest[written..],
                Err(Errno::AGAIN | Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}
