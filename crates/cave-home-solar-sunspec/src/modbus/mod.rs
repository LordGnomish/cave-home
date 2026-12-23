// SPDX-License-Identifier: Apache-2.0
//! Modbus TCP: reading and writing the registers of a device.
//!
//! Written from the application protocol, version 1.1b3
//! (<https://www.modbus.org/file/secure/modbusprotocolspecification.pdf>), and
//! the seven bytes that stand before each message on TCP.
//!
//! A [`Client`] is the one connection to a device. Many inverters take only
//! one, and answer one question at a time, so everybody who wants something of
//! the device asks the same client and waits for a turn. Behind one address
//! there can be several devices, each with a number of its own, the unit: an
//! inverter and its meter say.
//!
//! - Every question has a time. When there is no answer in time, or one that
//!   is none, the connection is closed, because nobody knows what comes next
//!   on it. That the device says that it cannot do something is an answer.
//! - The next question opens a connection again, after a pause that is longer
//!   each time ([`Pace`]).
//! - A question is asked again by itself only if the device has closed a
//!   connection on which nothing was said for a while, and an order is not:
//!   nobody knows whether it was carried out.

mod message;

pub use message::Refusal;

use cave_home_energy::{Address, Pace, Pauses};
use message::{HEAD, Request};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep_until, timeout};

/// The door at which devices listen for Modbus.
pub const PORT: u16 = 502;

/// The most registers one question can be for.
pub const MOST_READ: u16 = 125;
/// The most registers one order can be for.
pub const MOST_WRITTEN: usize = 123;

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ModbusError {
    /// Nobody is there.
    #[error("there is no connection to the device")]
    NoConnection,
    /// The device has not answered in time, or has closed the connection.
    #[error("the device does not answer")]
    Silence,
    /// What it says is no answer to the question.
    #[error("the device gives an answer that makes no sense")]
    Strange,
    /// The device does not do it.
    #[error("the device refuses: {0}")]
    Refused(Refusal),
    /// No question can be for so many registers, or for these.
    #[error("no device can be asked for that")]
    NotPossible,
}

/// The connection to a device.
#[derive(Debug)]
pub struct Client {
    address: Address,
    pace: Pace,
    line: Mutex<Line>,
}

#[derive(Debug)]
struct Line {
    /// Not there while somebody asks: who gives up asking takes the
    /// connection along.
    stream: Option<TcpStream>,
    /// The number of the last question.
    number: u16,
    pauses: Pauses,
    /// No connection is opened before.
    not_before: Option<Instant>,
}

/// What has become of a question on a connection.
enum Outcome {
    Answer(Vec<u16>),
    /// The device has closed the connection.
    Closed,
    Failed(ModbusError),
}

impl Client {
    /// A way to the device at `address`. It is not asked anything yet.
    #[must_use]
    pub fn new(address: Address, pace: Pace) -> Self {
        Self {
            address,
            pace,
            line: Mutex::new(Line {
                stream: None,
                number: 0,
                pauses: Pauses::new(pace),
                not_before: None,
            }),
        }
    }

    #[must_use]
    pub const fn address(&self) -> &Address {
        &self.address
    }

    /// The `count` registers of `unit` from `first` on, up to [`MOST_READ`].
    ///
    /// # Errors
    /// Any [`ModbusError`].
    pub async fn read_holding(
        &self,
        unit: u8,
        first: u16,
        count: u16,
    ) -> Result<Vec<u16>, ModbusError> {
        self.ask(unit, &Request::Holding { first, count }).await
    }

    /// The same for the registers that can only be read, which some devices
    /// have apart from the others.
    ///
    /// # Errors
    /// Any [`ModbusError`].
    pub async fn read_input(
        &self,
        unit: u8,
        first: u16,
        count: u16,
    ) -> Result<Vec<u16>, ModbusError> {
        self.ask(unit, &Request::Input { first, count }).await
    }

    /// Write one register.
    ///
    /// # Errors
    /// Any [`ModbusError`]. Unless it is [`ModbusError::Refused`] or
    /// [`ModbusError::NotPossible`] the device may have written it.
    pub async fn write_one(&self, unit: u8, address: u16, value: u16) -> Result<(), ModbusError> {
        let order = Request::WriteOne { address, value };
        self.ask(unit, &order).await.map(|_| ())
    }

    /// Write `values` to the registers from `first` on, up to
    /// [`MOST_WRITTEN`].
    ///
    /// # Errors
    /// Those of [`write_one`](Self::write_one).
    pub async fn write(&self, unit: u8, first: u16, values: &[u16]) -> Result<(), ModbusError> {
        let order = Request::Write { first, values };
        self.ask(unit, &order).await.map(|_| ())
    }

    async fn ask(&self, unit: u8, request: &Request<'_>) -> Result<Vec<u16>, ModbusError> {
        request.check()?;
        self.ask_on(&mut *self.line.lock().await, unit, request)
            .await
    }

    async fn ask_on(
        &self,
        line: &mut Line,
        unit: u8,
        request: &Request<'_>,
    ) -> Result<Vec<u16>, ModbusError> {
        if let Some(stream) = line.stream.take().filter(is_open) {
            match self.exchange(line, stream, unit, request).await {
                Outcome::Answer(values) => return Ok(values),
                Outcome::Closed if request.is_question() => {}
                Outcome::Closed => return Err(ModbusError::Silence),
                Outcome::Failed(error) => return Err(error),
            }
        }
        if let Some(moment) = line.not_before {
            sleep_until(moment).await;
        }
        let place = (self.address.host(), self.address.port());
        let connecting = timeout(self.pace.answer, TcpStream::connect(place)).await;
        let Ok(Ok(stream)) = connecting else {
            line.wait();
            return Err(ModbusError::NoConnection);
        };
        // A question is small and is to go out at once.
        let _ = stream.set_nodelay(true);
        match self.exchange(line, stream, unit, request).await {
            Outcome::Answer(values) => Ok(values),
            Outcome::Closed => {
                line.wait();
                Err(ModbusError::Silence)
            }
            Outcome::Failed(error) => {
                if !matches!(error, ModbusError::Refused(_)) {
                    line.wait();
                }
                Err(error)
            }
        }
    }

    /// Ask `request` on `stream`, and keep that for the next one if it is
    /// still good.
    async fn exchange(
        &self,
        line: &mut Line,
        mut stream: TcpStream,
        unit: u8,
        request: &Request<'_>,
    ) -> Outcome {
        line.number = line.number.wrapping_add(1);
        let message = request.message(line.number, unit);
        let asking = async {
            stream.write_all(&message).await.map_err(|_| None)?;
            let mut head = [0; HEAD];
            stream.read_exact(&mut head).await.map_err(|_| None)?;
            let length = message::length(head, line.number, unit).map_err(Some)?;
            let mut answer = vec![0; length];
            stream.read_exact(&mut answer).await.map_err(|_| None)?;
            request.read(&answer).map_err(Some)
        };
        let Ok(answer) = timeout(self.pace.answer, asking).await else {
            return Outcome::Failed(ModbusError::Silence);
        };
        if matches!(answer, Ok(_) | Err(Some(ModbusError::Refused(_)))) {
            line.stream = Some(stream);
            line.not_before = None;
            line.pauses.reset();
        }
        match answer {
            Ok(values) => Outcome::Answer(values),
            Err(None) => Outcome::Closed,
            Err(Some(error)) => Outcome::Failed(error),
        }
    }
}

impl Line {
    /// Have the next connection wait, longer than this one had to.
    fn wait(&mut self) {
        self.not_before = Some(Instant::now() + self.pauses.grow());
    }
}

/// Whether nothing has happened on `stream` since the last answer: the device
/// has not closed it, and has not said anything nobody has asked for.
fn is_open(stream: &TcpStream) -> bool {
    let read = stream.try_read(&mut [0]);
    read.is_err_and(|error| error.kind() == std::io::ErrorKind::WouldBlock)
}
