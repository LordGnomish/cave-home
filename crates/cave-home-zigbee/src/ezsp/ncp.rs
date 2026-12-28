// SPDX-License-Identifier: Apache-2.0
//! A stick that is connected: commands and their answers, and what it tells by
//! itself.
//!
//! From the "EZSP Reference Guide" of Silicon Labs (UG600, now on
//! docs.silabs.com, version 8.2.0) for protocol version 14 and later. The
//! layouts up to version 13, where a status is one byte and a message tag too,
//! are those of UG100 as the crate `ezsp` 24.0.0 (Paulmann Licht `GmbH`, MIT)
//! writes them down; that crate was read for the layouts, and no code is from
//! it.
//!
//! What differs between the two:
//!
//! | | 8 to 13 | 14 and later |
//! |---|---|---|
//! | status | `EmberStatus`, 1 byte | `sl_status_t`, 4 bytes |
//! | tag of a message | 1 byte | 2 bytes |
//! | sender and quality of a message | three fields | `sl_zigbee_rx_packet_info_t` |
//! | `messageSentHandler` | status behind the tag | status first |
//! | `sendBroadcast` | – | alias and sequence |

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, timeout};

use super::link::{Down, Link, LinkEvent};
use super::port::Line;
use super::wire::{Reader, Writer};

/// The protocol versions whose documents have been read: 8 is the first with
/// frames of this form, 20 that of the newest reference (9.2.0).
const OLDEST: u8 = 8;
const NEWEST: u8 = 20;
/// The version that is asked for first.
const FIRST_GUESS: u8 = 13;
/// The first version with `sl_status_t`.
const WIDE: u8 = 14;
/// The first version with the security manager and its keys.
const SECURITY_MANAGER: u8 = 13;

/// How long a stick may take for the answer to a command, and for a write.
const ANSWER: Duration = Duration::from_secs(10);
const WRITE: Duration = Duration::from_secs(5);
/// How many callbacks wait for whoever reads them, and how many more are kept
/// before the stick is told to hold the next ones back.
const CALLBACKS: usize = 64;
const BACKLOG: usize = 32;
/// And how many until the stick is given up. It has been told to wait long
/// before.
const MOST: usize = 1000;

/// The frame ids in use ("Numeric List of Frames").
mod id {
    pub const VERSION: u16 = 0x0000;
    pub const ADD_ENDPOINT: u16 = 0x0002;
    pub const NETWORK_INIT: u16 = 0x0017;
    pub const STACK_STATUS: u16 = 0x0019;
    pub const START_SCAN: u16 = 0x001a;
    pub const SCAN_COMPLETE: u16 = 0x001c;
    pub const FORM_NETWORK: u16 = 0x001e;
    pub const LEAVE_NETWORK: u16 = 0x0020;
    pub const PERMIT_JOINING: u16 = 0x0022;
    pub const TRUST_CENTER_JOIN: u16 = 0x0024;
    pub const GET_EUI64: u16 = 0x0026;
    pub const GET_NETWORK_PARAMETERS: u16 = 0x0028;
    pub const SEND_UNICAST: u16 = 0x0034;
    pub const SEND_BROADCAST: u16 = 0x0036;
    pub const MESSAGE_SENT: u16 = 0x003f;
    pub const INCOMING_MESSAGE: u16 = 0x0045;
    pub const ENERGY_SCAN_RESULT: u16 = 0x0048;
    pub const SET_CONFIGURATION: u16 = 0x0053;
    pub const SET_POLICY: u16 = 0x0055;
    pub const INVALID_COMMAND: u16 = 0x0058;
    pub const LOOKUP_EUI64: u16 = 0x0061;
    pub const SET_INITIAL_SECURITY: u16 = 0x0068;
    pub const GET_VALUE: u16 = 0x00aa;
    pub const SET_VALUE: u16 = 0x00ab;
    pub const IMPORT_TRANSIENT_KEY: u16 = 0x0111;
    pub const EXPORT_TRANSIENT_KEY: u16 = 0x0113;
}

/// Why a stick has not done what it was asked for.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum NcpError {
    /// The connection has ended.
    #[error("the connection to the stick has ended: {0}")]
    Gone(String),
    /// The stick speaks a version of its protocol from before this one.
    #[error("the software of the stick is too old (protocol {0})")]
    TooOld(u8),
    /// The stick speaks a version nobody here knows.
    #[error("the software of the stick is too new (protocol {0})")]
    TooNew(u8),
    /// The command is not one of this stick.
    #[error("the stick does not know the command {0:#06x}")]
    Unknown(u16),
    /// The command was answered with this status.
    #[error("the stick refused the command {id:#06x} ({status:?})")]
    Refused { id: u16, status: Status },
    /// The answer does not have the form of the reference.
    #[error("the answer to the command {0:#06x} cannot be read")]
    Unreadable(u16),
}

/// A status of either kind, as far as it makes a difference here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Ok,
    NetworkUp,
    NetworkDown,
    /// The stick is in no network.
    NotJoined,
    /// It has no room for this at the moment.
    Busy,
    Other(u32),
}

impl Status {
    /// `EmberStatus`: UG100, "Named Values".
    const fn narrow(value: u8) -> Self {
        match value {
            0x00 => Self::Ok,
            0x90 => Self::NetworkUp,
            0x91 => Self::NetworkDown,
            0x93 => Self::NotJoined,
            // NO_BUFFERS, MAC_TRANSMIT_QUEUE_FULL, MAX_MESSAGE_LIMIT_REACHED
            // and NETWORK_BUSY.
            0x18 | 0x39 | 0x72 | 0xa1 => Self::Busy,
            other => Self::Other(other as u32),
        }
    }

    /// `sl_status_t`: "Status Codes" of the Gecko Platform reference.
    const fn wide(value: u32) -> Self {
        match value {
            0x0000 => Self::Ok,
            0x0015 => Self::NetworkUp,
            0x0016 => Self::NetworkDown,
            0x0017 => Self::NotJoined,
            // BUSY, ALLOCATION_FAILED, NO_MORE_RESOURCE, TRANSMIT_BUSY and
            // ZIGBEE_MAX_MESSAGE_LIMIT_REACHED.
            0x0004 | 0x0019 | 0x001a | 0x0034 | 0x0c03 => Self::Busy,
            other => Self::Other(other),
        }
    }
}

/// `sl_zigbee_aps_frame_t`, without what nothing here uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApsFrame {
    pub profile: u16,
    pub cluster: u16,
    pub source_endpoint: u8,
    pub destination_endpoint: u8,
    pub options: u16,
}

/// `sl_zigbee_aps_option_t`.
pub mod aps_option {
    /// Encrypt it with the key that the hub shares with the receiver.
    pub const ENCRYPTION: u16 = 0x0020;
    /// Repeat the message until its receiver has confirmed it.
    pub const RETRY: u16 = 0x0040;
    pub const ENABLE_ROUTE_DISCOVERY: u16 = 0x0100;
}

/// A message from the network.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Incoming {
    /// Whether it was sent to the hub alone.
    pub unicast: bool,
    pub aps: ApsFrame,
    pub sender: u16,
    pub quality: u8,
    pub message: Vec<u8>,
}

/// What has become of a device (`sl_zigbee_device_update_t`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceUpdate {
    /// It is back, with the network key it had.
    SecuredRejoin,
    /// It has joined as if for the first time.
    Join,
    Left,
    /// It is back, and had to be given the network key again.
    UnsecuredRejoin,
}

/// What a stick tells by itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Callback {
    StackStatus(Status),
    Message(Incoming),
    /// The message with this tag has arrived, or not.
    Sent {
        tag: u16,
        delivered: bool,
    },
    Device {
        short: u16,
        eui64: u64,
        update: DeviceUpdate,
    },
    /// How loud it is on a channel, in dBm.
    Energy {
        channel: u8,
        rssi: i8,
    },
    ScanComplete,
    /// The connection has ended. Nothing comes after this.
    Gone(NcpError),
}

/// `sl_zigbee_network_parameters_t`, without the list of channels and the
/// network manager, which this hub never sets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NetworkParameters {
    pub extended_pan_id: u64,
    pub pan_id: u16,
    pub power: i8,
    pub channel: u8,
}

struct Ask {
    id: u16,
    /// In the form that every version understands ("EZSP Version Command –
    /// Legacy Frame Format").
    legacy: bool,
    parameters: Vec<u8>,
    answer: oneshot::Sender<Result<Vec<u8>, NcpError>>,
}

/// The way to a stick that is connected. A clone is the same way. The
/// connection ends with the last of them.
#[derive(Clone, Debug)]
pub struct Ncp {
    asks: mpsc::Sender<Ask>,
    dialect: Arc<Dialect>,
}

impl Ncp {
    /// Have the stick at the other end of `line` start afresh, and agree on a
    /// version with it.
    ///
    /// # Errors
    /// Nobody there speaks the protocol, or not in a version that is known.
    pub async fn connect(
        line: Box<dyn Line>,
    ) -> Result<(Self, mpsc::Receiver<Callback>), NcpError> {
        let (asks, asked) = mpsc::channel(16);
        let (callbacks, told) = mpsc::channel(CALLBACKS);
        let (up, is_up) = oneshot::channel();
        // Until a version is agreed on there are no callbacks to be read.
        let dialect = Arc::new(Dialect::default());
        let driver = Driver {
            line,
            link: Link::new(),
            dialect: dialect.clone(),
            callbacks,
            backlog: VecDeque::new(),
            sequence: 0,
            current: None,
            up: Some(up),
        };
        tokio::spawn(driver.run(asked));
        is_up
            .await
            .unwrap_or_else(|_| Err(NcpError::Gone("it has not started".to_owned())))?;
        let ncp = Self { asks, dialect };
        let mut version = ncp.version(FIRST_GUESS, true).await?;
        if version < OLDEST {
            return Err(NcpError::TooOld(version));
        }
        if version > NEWEST {
            return Err(NcpError::TooNew(version));
        }
        if version != FIRST_GUESS {
            // The stick does nothing before it has been asked for its own.
            version = ncp.version(version, false).await?;
        }
        ncp.dialect.version.store(version, Ordering::Release);
        Ok((ncp, told))
    }

    async fn version(&self, desired: u8, legacy: bool) -> Result<u8, NcpError> {
        let answer = self.ask_as(id::VERSION, vec![desired], legacy).await?;
        answer
            .first()
            .copied()
            .ok_or(NcpError::Unreadable(id::VERSION))
    }

    /// The protocol version of the stick.
    #[must_use]
    pub fn protocol(&self) -> u8 {
        self.dialect.version.load(Ordering::Acquire)
    }

    async fn ask(&self, id: u16, parameters: Writer) -> Result<Vec<u8>, NcpError> {
        self.ask_as(id, parameters.0, false).await
    }

    async fn ask_as(
        &self,
        id: u16,
        parameters: Vec<u8>,
        legacy: bool,
    ) -> Result<Vec<u8>, NcpError> {
        let (answer, answered) = oneshot::channel();
        let ask = Ask {
            id,
            legacy,
            parameters,
            answer,
        };
        let gone = || NcpError::Gone("it is not there any more".to_owned());
        self.asks.send(ask).await.map_err(|_| gone())?;
        answered.await.unwrap_or_else(|_| Err(gone()))
    }

    /// Ask for something whose answer is a status and `rest` more bytes.
    async fn ask_status(
        &self,
        id: u16,
        parameters: Writer,
        rest: usize,
    ) -> Result<(Status, Vec<u8>), NcpError> {
        let answer = self.ask(id, parameters).await?;
        // Some answers of version 13 have the wide status already, so the
        // length decides and not the version.
        let mut reader = Reader(&answer);
        let status = if answer.len() >= rest + 4 {
            reader.u32().map(Status::wide)
        } else {
            reader.u8().map(Status::narrow)
        };
        let status = status.ok_or(NcpError::Unreadable(id))?;
        Ok((status, reader.0.to_vec()))
    }

    /// Ask for something that is to be [`Status::Ok`].
    async fn order(&self, id: u16, parameters: Writer) -> Result<(), NcpError> {
        match self.ask_status(id, parameters, 0).await? {
            (Status::Ok, _) => Ok(()),
            (status, _) => Err(NcpError::Refused { id, status }),
        }
    }

    /// Set `value` for the configuration `which` (`sl_zigbee_ezsp_config_id_t`).
    ///
    /// # Errors
    /// As for every command, and also if the stick has no room for `value`.
    pub async fn configure(&self, which: u8, value: u16) -> Result<(), NcpError> {
        let parameters = Writer::default().u8(which).u16(value);
        self.order(id::SET_CONFIGURATION, parameters).await
    }

    /// Set the policy `which` to `decision`.
    ///
    /// # Errors
    /// As for every command.
    pub async fn set_policy(&self, which: u8, decision: u8) -> Result<(), NcpError> {
        let parameters = Writer::default().u8(which).u8(decision);
        self.order(id::SET_POLICY, parameters).await
    }

    /// Say what the hub itself is to other devices.
    ///
    /// # Errors
    /// As for every command.
    pub async fn add_endpoint(
        &self,
        endpoint: u8,
        profile: u16,
        device: u16,
        inputs: &[u16],
        outputs: &[u16],
    ) -> Result<(), NcpError> {
        let count = |list: &[u16]| u8::try_from(list.len()).unwrap_or(u8::MAX);
        let mut parameters = Writer::default()
            .u8(endpoint)
            .u16(profile)
            .u16(device)
            .u8(0)
            .u8(count(inputs))
            .u8(count(outputs));
        for cluster in inputs.iter().chain(outputs) {
            parameters = parameters.u16(*cluster);
        }
        self.order(id::ADD_ENDPOINT, parameters).await
    }

    /// The address of the stick, which is for ever.
    ///
    /// # Errors
    /// As for every command.
    pub async fn eui64(&self) -> Result<u64, NcpError> {
        let answer = self.ask(id::GET_EUI64, Writer::default()).await?;
        Reader(&answer)
            .u64()
            .ok_or(NcpError::Unreadable(id::GET_EUI64))
    }

    /// Go on with the network the stick knows. `false` if it knows none.
    ///
    /// # Errors
    /// As for every command.
    pub async fn resume_network(&self) -> Result<bool, NcpError> {
        let id = id::NETWORK_INIT;
        let options = Writer::default().u16(0);
        match self.ask_status(id, options, 0).await?.0 {
            Status::Ok => Ok(true),
            Status::NotJoined => Ok(false),
            status => Err(NcpError::Refused { id, status }),
        }
    }

    /// Prepare the keys of a network that is formed next
    /// (`sl_zigbee_initial_security_state_t`).
    ///
    /// # Errors
    /// As for every command.
    pub async fn set_initial_security(
        &self,
        options: u16,
        link_key: &[u8; 16],
        network_key: &[u8; 16],
        sequence: u8,
    ) -> Result<(), NcpError> {
        let parameters = Writer::default()
            .u16(options)
            .bytes(link_key)
            .bytes(network_key)
            .u8(sequence)
            .u64(0);
        self.order(id::SET_INITIAL_SECURITY, parameters).await
    }

    /// Form a network. It is there once the stick has said
    /// [`Status::NetworkUp`].
    ///
    /// # Errors
    /// As for every command.
    pub async fn form_network(&self, network: NetworkParameters) -> Result<(), NcpError> {
        let [power] = network.power.to_le_bytes();
        let parameters = Writer::default()
            .u64(network.extended_pan_id)
            .u16(network.pan_id)
            .u8(power)
            .u8(network.channel)
            // Join method, network manager, update id and channels: only for
            // a network that is joined by hand.
            .u8(0)
            .u16(0)
            .u8(0)
            .u32(1 << network.channel);
        self.order(id::FORM_NETWORK, parameters).await
    }

    /// Give up the network of the stick.
    ///
    /// # Errors
    /// As for every command.
    pub async fn leave_network(&self) -> Result<(), NcpError> {
        self.order(id::LEAVE_NETWORK, Writer::default()).await
    }

    /// The network the stick is in.
    ///
    /// # Errors
    /// As for every command.
    pub async fn network_parameters(&self) -> Result<NetworkParameters, NcpError> {
        let id = id::GET_NETWORK_PARAMETERS;
        let (status, rest) = self.ask_status(id, Writer::default(), 21).await?;
        if status != Status::Ok {
            return Err(NcpError::Refused { id, status });
        }
        let mut reader = Reader(rest.get(1..).unwrap_or_default());
        let parameters = (|| {
            Some(NetworkParameters {
                extended_pan_id: reader.u64()?,
                pan_id: reader.u16()?,
                power: reader.i8()?,
                channel: reader.u8()?,
            })
        })();
        parameters.ok_or(NcpError::Unreadable(id))
    }

    /// Let new devices join through the stick itself for `seconds`, or not any
    /// more with 0.
    ///
    /// # Errors
    /// As for every command.
    pub async fn permit_joining(&self, seconds: u8) -> Result<(), NcpError> {
        self.order(id::PERMIT_JOINING, Writer::default().u8(seconds))
            .await
    }

    /// Have the stick keep `key` for the device `eui64` for a few minutes, so
    /// that it can join with that and no other key.
    ///
    /// # Errors
    /// As for every command. [`NcpError::Unknown`] if the software of the
    /// stick is from before protocol 13: it has another command for this,
    /// whose number is in no document that could be read.
    pub async fn allow_with_key(&self, eui64: u64, key: &[u8; 16]) -> Result<(), NcpError> {
        let id = id::IMPORT_TRANSIENT_KEY;
        if self.protocol() < SECURITY_MANAGER {
            return Err(NcpError::Unknown(id));
        }
        // The reference of version 14 has the address and the key. For
        // version 13 there are flags behind them, or also a context before
        // them, depending on the source. A stick reads what it knows and
        // leaves the rest, so the one form is tried, and then the other if
        // there is no key for the address.
        let plain = Writer::default().u64(eui64).bytes(key).u8(0);
        let imported = self.order(id, plain).await;
        if imported.is_ok() && self.has_key_for(eui64).await? {
            return Ok(());
        }
        if self.is_wide() {
            return Err(imported.err().unwrap_or(NcpError::Unreadable(id)));
        }
        let with_context = Writer::default()
            .bytes(&[0; 18])
            .u64(eui64)
            .bytes(key)
            .u8(0);
        self.order(id, with_context).await?;
        if self.has_key_for(eui64).await? {
            Ok(())
        } else {
            Err(NcpError::Unreadable(id))
        }
    }

    /// Whether the stick keeps a key for `eui64`. The key itself is in the
    /// answer and goes nowhere.
    async fn has_key_for(&self, eui64: u64) -> Result<bool, NcpError> {
        let answer = self
            .ask(id::EXPORT_TRANSIENT_KEY, Writer::default().u64(eui64))
            .await?;
        Ok(Reader(&answer).u32() == Some(0))
    }

    /// The value `which` of the stick (`sl_zigbee_ezsp_value_id_t`).
    ///
    /// # Errors
    /// As for every command.
    pub async fn value(&self, which: u8) -> Result<Vec<u8>, NcpError> {
        let id = id::GET_VALUE;
        let answer = self.ask(id, Writer::default().u8(which)).await?;
        let mut reader = Reader(&answer);
        let status = self.status(&mut reader).ok_or(NcpError::Unreadable(id))?;
        if status != Status::Ok {
            return Err(NcpError::Refused { id, status });
        }
        let value = reader.u8().and_then(|count| reader.bytes(count.into()));
        Ok(value.ok_or(NcpError::Unreadable(id))?.to_vec())
    }

    /// Set the value `which` of the stick.
    ///
    /// # Errors
    /// As for every command.
    pub async fn set_value(&self, which: u8, value: &[u8]) -> Result<(), NcpError> {
        let parameters = Writer::default().u8(which).counted(value);
        self.order(id::SET_VALUE, parameters).await
    }

    /// The long address of the device with the address `short`, if the stick
    /// knows it.
    ///
    /// # Errors
    /// As for every command.
    pub async fn eui64_of(&self, short: u16) -> Result<Option<u64>, NcpError> {
        let id = id::LOOKUP_EUI64;
        let (status, rest) = self.ask_status(id, Writer::default().u16(short), 8).await?;
        let eui64 = Reader(&rest).u64();
        Ok(eui64.filter(|eui64| status == Status::Ok && *eui64 != 0 && *eui64 != u64::MAX))
    }

    /// Send `message` to one device. What becomes of it is told by
    /// [`Callback::Sent`] with the same tag. Of the tag only as much counts as
    /// this version has room for: [`tags`](Self::tags).
    ///
    /// # Errors
    /// As for every command. A refusal of the message itself is a status.
    pub async fn send_unicast(
        &self,
        short: u16,
        aps: ApsFrame,
        tag: u16,
        message: &[u8],
    ) -> Result<Status, NcpError> {
        // SL_ZIGBEE_OUTGOING_DIRECT
        let parameters = Writer::default().u8(0).u16(short);
        let parameters = self.with_message(parameters, aps, None, tag, message);
        Ok(self.ask_status(id::SEND_UNICAST, parameters, 1).await?.0)
    }

    /// Send `message` to every device that `destination` stands for.
    ///
    /// # Errors
    /// As for every command. A refusal of the message itself is a status.
    pub async fn send_broadcast(
        &self,
        destination: u16,
        aps: ApsFrame,
        tag: u16,
        message: &[u8],
    ) -> Result<Status, NcpError> {
        let parameters = if self.is_wide() {
            // No other sender than the stick (SL_ZIGBEE_NULL_NODE_ID).
            Writer::default().u16(0xffff).u16(destination).u8(0)
        } else {
            Writer::default().u16(destination)
        };
        let parameters = self.with_message(parameters, aps, Some(0), tag, message);
        Ok(self.ask_status(id::SEND_BROADCAST, parameters, 1).await?.0)
    }

    fn with_message(
        &self,
        parameters: Writer,
        aps: ApsFrame,
        radius: Option<u8>,
        tag: u16,
        message: &[u8],
    ) -> Writer {
        let mut parameters = parameters
            .u16(aps.profile)
            .u16(aps.cluster)
            .u8(aps.source_endpoint)
            .u8(aps.destination_endpoint)
            .u16(aps.options)
            // Group and sequence number, which the stick fills in.
            .u16(0)
            .u8(0);
        if self.dialect.has_radius.load(Ordering::Acquire) {
            parameters = parameters.u8(0);
        }
        if let Some(radius) = radius {
            parameters = parameters.u8(radius);
        }
        let [low, high] = tag.to_le_bytes();
        parameters = parameters.u8(low);
        if self.is_wide() {
            parameters = parameters.u8(high);
        }
        parameters.counted(message)
    }

    /// The highest tag a message can have.
    #[must_use]
    pub fn tags(&self) -> u16 {
        if self.is_wide() { u16::MAX } else { 0xff }
    }

    /// Listen how loud it is on the channels of `mask`, for `2^duration + 1`
    /// periods of 15 ms each.
    ///
    /// # Errors
    /// As for every command.
    pub async fn scan_energy(&self, mask: u32, duration: u8) -> Result<(), NcpError> {
        // SL_ZIGBEE_EZSP_ENERGY_SCAN
        let parameters = Writer::default().u8(0).u32(mask).u8(duration);
        self.order(id::START_SCAN, parameters).await
    }

    fn is_wide(&self) -> bool {
        self.dialect.is_wide()
    }

    fn status(&self, reader: &mut Reader<'_>) -> Option<Status> {
        self.dialect.status(reader)
    }
}

/// How the version of the stick writes things.
#[derive(Debug, Default)]
struct Dialect {
    version: std::sync::atomic::AtomicU8,
    /// Whether an APS frame has a radius behind its sequence number.
    ///
    /// The structure in the reference has one. But so has that of version 13
    /// in the API reference of its release, and there it is not on the line.
    /// So it is left out until a message of the stick has one.
    has_radius: AtomicBool,
}

impl Dialect {
    fn is_wide(&self) -> bool {
        self.version.load(Ordering::Acquire) >= WIDE
    }

    fn status(&self, reader: &mut Reader<'_>) -> Option<Status> {
        if self.is_wide() {
            reader.u32().map(Status::wide)
        } else {
            reader.u8().map(Status::narrow)
        }
    }

    /// Read the APS frame at the front of a callback of `total` bytes, in
    /// which `before` bytes stand before it and `behind` bytes between it and
    /// the count of the message.
    fn aps(
        &self,
        reader: &mut Reader<'_>,
        frame: &[u8],
        before: usize,
        behind: usize,
    ) -> Option<ApsFrame> {
        if self.is_wide() {
            // The count tells which of the two forms it is. Many sticks send a
            // byte more behind the message. The form that is known stays as
            // long as it fits: the other one can fit by chance.
            let fits = |aps: usize| {
                let place = before + aps + behind;
                let end = frame
                    .get(place)
                    .map(|count| place + 1 + usize::from(*count));
                end.is_some_and(|end| end == frame.len() || end + 1 == frame.len())
            };
            let known = self.has_radius.load(Ordering::Acquire);
            let (this, other) = if known { (12, 11) } else { (11, 12) };
            if !fits(this) && fits(other) {
                self.has_radius.store(!known, Ordering::Release);
            }
        }
        let aps = ApsFrame {
            profile: reader.u16()?,
            cluster: reader.u16()?,
            source_endpoint: reader.u8()?,
            destination_endpoint: reader.u8()?,
            options: reader.u16()?,
        };
        reader.bytes(3)?;
        if self.is_wide() && self.has_radius.load(Ordering::Acquire) {
            reader.u8()?;
        }
        Some(aps)
    }

    /// What the callback `id` says. `None` if it cannot be read, or nobody
    /// here has a use for it.
    fn callback(&self, id: u16, parameters: &[u8]) -> Option<Callback> {
        let mut reader = Reader(parameters);
        Some(match id {
            id::STACK_STATUS => Callback::StackStatus(self.status(&mut reader)?),
            id::INCOMING_MESSAGE => {
                // SL_ZIGBEE_INCOMING_UNICAST and its reply.
                let kind = reader.u8()?;
                let aps = self.aps(&mut reader, parameters, 1, 18)?;
                let (sender, quality) = if self.is_wide() {
                    let sender = reader.u16()?;
                    reader.bytes(10)?;
                    let quality = reader.u8()?;
                    reader.bytes(5)?;
                    (sender, quality)
                } else {
                    let quality = reader.u8()?;
                    reader.u8()?;
                    let sender = reader.u16()?;
                    reader.bytes(2)?;
                    (sender, quality)
                };
                let count = reader.u8()?;
                Callback::Message(Incoming {
                    unicast: kind <= 1,
                    aps,
                    sender,
                    quality,
                    // Sticks have been seen to send a byte more behind it.
                    message: reader.bytes(count.into())?.to_vec(),
                })
            }
            id::MESSAGE_SENT => {
                let (tag, status) = if self.is_wide() {
                    let status = self.status(&mut reader)?;
                    reader.bytes(3)?;
                    self.aps(&mut reader, parameters, 7, 2)?;
                    (reader.u16()?, status)
                } else {
                    reader.bytes(3)?;
                    self.aps(&mut reader, parameters, 3, 2)?;
                    (reader.u8()?.into(), self.status(&mut reader)?)
                };
                Callback::Sent {
                    tag,
                    delivered: status == Status::Ok,
                }
            }
            id::TRUST_CENTER_JOIN => {
                // SL_ZIGBEE_DENY_JOIN (`sl_zigbee_join_decision_t`)
                const DENIED: u8 = 0x02;
                let (short, eui64) = (reader.u16()?, reader.u64()?);
                let update = match reader.u8()? {
                    0 => DeviceUpdate::SecuredRejoin,
                    1 => DeviceUpdate::Join,
                    2 => DeviceUpdate::Left,
                    3 => DeviceUpdate::UnsecuredRejoin,
                    _ => return None,
                };
                if reader.u8()? == DENIED {
                    // It has tried and is not in the network.
                    return None;
                }
                Callback::Device {
                    short,
                    eui64,
                    update,
                }
            }
            id::ENERGY_SCAN_RESULT => Callback::Energy {
                channel: reader.u8()?,
                rssi: reader.i8()?,
            },
            id::SCAN_COMPLETE => Callback::ScanComplete,
            _ => return None,
        })
    }
}

/// The command that waits for its answer.
struct Current {
    ask: Ask,
    sequence: u8,
    until: Instant,
}

/// What reads and writes the line, for as long as the connection lives.
struct Driver {
    line: Box<dyn Line>,
    link: Link,
    dialect: Arc<Dialect>,
    callbacks: mpsc::Sender<Callback>,
    /// Callbacks for which there is no room in the channel.
    backlog: VecDeque<Callback>,
    sequence: u8,
    current: Option<Current>,
    /// Told when the stick has started, or that it does not.
    up: Option<oneshot::Sender<Result<(), NcpError>>>,
}

impl Driver {
    async fn run(mut self, asks: mpsc::Receiver<Ask>) {
        let error = self.drive(asks).await;
        if let Some(up) = self.up.take() {
            // Nobody waits any longer if this fails.
            let _ = up.send(Err(error.clone()));
        }
        if let Some(current) = self.current.take() {
            let _ = current.ask.answer.send(Err(error.clone()));
        }
        let Self {
            line,
            backlog,
            callbacks,
            ..
        } = self;
        // The stick is free, also if nobody listens to the rest for a while.
        drop(line);
        for callback in backlog {
            if callbacks.send(callback).await.is_err() {
                return;
            }
        }
        let _ = callbacks.send(Callback::Gone(error)).await;
    }

    async fn drive(&mut self, mut asks: mpsc::Receiver<Ask>) -> NcpError {
        let mut buffer = [0_u8; 1024];
        self.link.start(Instant::now().into_std());
        loop {
            let output = self.link.take_output();
            if !output.is_empty() {
                match timeout(WRITE, self.line.write_all(&output)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => return NcpError::Gone(error.to_string()),
                    Err(_) => return NcpError::Gone("it takes nothing any more".to_owned()),
                }
            }
            while let Some(event) = self.link.next_event() {
                match event {
                    LinkEvent::Up { .. } => {
                        if let Some(up) = self.up.take() {
                            let _ = up.send(Ok(()));
                        }
                    }
                    LinkEvent::Data(frame) => self.take(&frame),
                    LinkEvent::Down(why) => return NcpError::Gone(reason(why).to_owned()),
                }
            }
            while !self.backlog.is_empty() {
                let Ok(room) = self.callbacks.try_reserve() else {
                    break;
                };
                if let Some(callback) = self.backlog.pop_front() {
                    room.send(callback);
                }
            }
            if self.backlog.len() > MOST {
                return NcpError::Gone(
                    "it says more, and faster, than this hub can take".to_owned(),
                );
            }
            let now = Instant::now();
            self.link
                .set_ready(self.backlog.len() < BACKLOG, now.into_std());
            if self.current.as_ref().is_some_and(|ask| now >= ask.until) {
                return NcpError::Gone("it does not answer".to_owned());
            }
            let due = self.link.deadline().map(Instant::from_std);
            let until = self.current.as_ref().map(|current| current.until);
            let wake = due.into_iter().chain(until).min();
            tokio::select! {
                read = self.line.read(&mut buffer) => match read {
                    Ok(0) => return NcpError::Gone("the line is closed".to_owned()),
                    Ok(count) => {
                        self.link.receive(&buffer[..count], Instant::now().into_std());
                    }
                    Err(error) => return NcpError::Gone(error.to_string()),
                },
                // One command at a time: "The host initiates a two-message
                // transaction".
                ask = asks.recv(), if self.current.is_none() && self.up.is_none() => {
                    let Some(ask) = ask else {
                        return NcpError::Gone("nobody needs it any more".to_owned());
                    };
                    self.ask(ask);
                }
                () = tokio::time::sleep_until(wake.unwrap_or(now)), if wake.is_some() => {
                    self.link.tick(Instant::now().into_std());
                }
                // There is room again, which the next round makes use of.
                room = has_room(&self.callbacks), if !self.backlog.is_empty() => if !room {
                    return NcpError::Gone("nobody listens any more".to_owned());
                }
            }
        }
    }

    fn ask(&mut self, ask: Ask) {
        let sequence = self.sequence;
        self.sequence = sequence.wrapping_add(1);
        let frame = if ask.legacy {
            Writer::default().u8(sequence).u8(0).u8(0)
        } else {
            // "Frame Control Low Byte" of a command, and "Frame Format
            // Version" 1.
            Writer::default().u8(sequence).u8(0).u8(1).u16(ask.id)
        };
        let now = Instant::now();
        self.link
            .send(frame.bytes(&ask.parameters).0, now.into_std());
        self.current = Some(Current {
            ask,
            sequence,
            until: now + ANSWER,
        });
    }

    /// Take an EZSP frame: the answer to the command that waits, or a
    /// callback.
    fn take(&mut self, frame: &[u8]) {
        // The answer to a legacy command has a header of three bytes.
        let is_legacy = |current: &Current| current.ask.legacy && frame.len() == 7;
        let (id, parameters) = if self.current.as_ref().is_some_and(is_legacy) {
            (id::VERSION, &frame[3..])
        } else if let [_, _, _, low, high, parameters @ ..] = frame {
            (u16::from_le_bytes([*low, *high]), parameters)
        } else {
            return;
        };
        let (sequence, control) = (frame[0], frame[1]);
        // "Callback Types": neither bit is set in the answer to a command.
        if control & 0x18 != 0 {
            // Many are of no use here, and their number says nothing to anybody.
            self.backlog.extend(self.dialect.callback(id, parameters));
            return;
        }
        let is_answer = |current: &mut Current| {
            current.sequence == sequence && (current.ask.id == id || id == id::INVALID_COMMAND)
        };
        if let Some(current) = self.current.take_if(is_answer) {
            let answer = if id == id::INVALID_COMMAND {
                Err(NcpError::Unknown(current.ask.id))
            } else {
                Ok(parameters.to_vec())
            };
            // Whoever has asked may not wait any longer.
            let _ = current.ask.answer.send(answer);
        }
    }
}

async fn has_room(callbacks: &mpsc::Sender<Callback>) -> bool {
    callbacks.reserve().await.is_ok()
}

const fn reason(why: Down) -> &'static str {
    match why {
        Down::Silent => "it does not answer",
        Down::OtherVersion(_) => "it speaks another protocol",
        Down::NoAnswer => "it does not answer any more",
        Down::Restarted(_) => "it has started afresh",
        Down::Failed(_) => "it has reported a fault",
    }
}
