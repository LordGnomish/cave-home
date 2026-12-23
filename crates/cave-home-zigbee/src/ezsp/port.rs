// SPDX-License-Identifier: Apache-2.0
//! The line to a stick: a serial port, or a socket of a stick that is
//! somewhere on the network and passes on what a serial port would.

use std::fmt;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec};
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::termios::{ControlModes, InputModes, OptionalActions, QueueSelector};
use tokio::io::{
    AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf,
};
use tokio::net::TcpStream;
use tokio::runtime::Handle;

/// `BAUD_RATE` of the UART gateway reference, "Configuration Parameters". The
/// firmware that comes with the usual sticks has it too.
const SPEED: u32 = 115_200;

/// How much may be on its way between a serial port and its reader.
const ON_THE_WAY: usize = 4096;

/// How often a thread that waits for a serial port looks whether it is still
/// needed: every fifth of a second.
const LOOK: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 200_000_000,
};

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
    rustix::termios::ioctl_tiocexcl(&port)?;
    let mut settings = rustix::termios::tcgetattr(&port)?;
    settings.make_raw();
    settings.set_speed(SPEED)?;
    settings.control_modes |= ControlModes::CREAD | ControlModes::CLOCAL;
    settings
        .control_modes
        .set(ControlModes::CRTSCTS, flow_control);
    settings.control_modes &= !ControlModes::CSTOPB;
    settings.input_modes &= !(InputModes::IXON | InputModes::IXOFF | InputModes::IXANY);
    rustix::termios::tcsetattr(&port, OptionalActions::Now, &settings)?;
    rustix::termios::tcflush(&port, QueueSelector::IOFlush)?;

    let (line, threads) = tokio::io::duplex(ON_THE_WAY);
    let (to_port, from_port) = tokio::io::split(threads);
    let runtime = Handle::try_current().map_err(io::Error::other)?;
    let port = Arc::new(port);
    let closed = Arc::new(AtomicBool::new(false));
    let (reader, writer) = (port.clone(), port);
    let (reader_runtime, reader_closed) = (runtime.clone(), closed.clone());
    std::thread::Builder::new()
        .name("zigbee-read".to_owned())
        .spawn(move || {
            // Either way the line ends, which is all there is to say.
            let _ = read_port(&reader, from_port, &reader_runtime, &reader_closed);
            reader_closed.store(true, Ordering::Release);
        })?;
    std::thread::Builder::new()
        .name("zigbee-write".to_owned())
        .spawn(move || {
            let _ = write_port(&writer, to_port, &runtime, &closed);
            closed.store(true, Ordering::Release);
        })?;
    Ok(line)
}

/// Wait until the port is ready for `what`, or `closed` is set.
fn wait(port: &OwnedFd, what: PollFlags, closed: &AtomicBool) -> io::Result<()> {
    while !closed.load(Ordering::Acquire) {
        let mut ports = [PollFd::new(port, what)];
        match rustix::event::poll(&mut ports, Some(&LOOK)) {
            Ok(0) | Err(Errno::INTR) => {}
            Ok(_) if ports[0].revents().contains(what) => return Ok(()),
            // It has been pulled out.
            Ok(_) => break,
            Err(error) => return Err(error.into()),
        }
    }
    Err(io::ErrorKind::BrokenPipe.into())
}

fn read_port(
    port: &OwnedFd,
    mut line: WriteHalf<DuplexStream>,
    runtime: &Handle,
    closed: &AtomicBool,
) -> io::Result<()> {
    let mut buffer = [0_u8; 1024];
    loop {
        wait(port, PollFlags::IN, closed)?;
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
    closed: &AtomicBool,
) -> io::Result<()> {
    let mut buffer = [0_u8; 1024];
    loop {
        let count = runtime.block_on(line.read(&mut buffer))?;
        if count == 0 {
            return Ok(());
        }
        let mut rest = &buffer[..count];
        while !rest.is_empty() {
            wait(port, PollFlags::OUT, closed)?;
            match rustix::io::write(port, rest) {
                Ok(written) => rest = &rest[written..],
                Err(Errno::AGAIN | Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}
