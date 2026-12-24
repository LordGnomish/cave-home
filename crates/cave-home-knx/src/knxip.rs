// SPDX-License-Identifier: Apache-2.0
//! KNXnet/IP: the frames between the hub and a KNX interface or router.
//!
//! Every frame starts with six bytes, the length of this head, the version of
//! the protocol, two for the service and two for the length of the whole:
//!
//! ```text
//!   06 10 | service | length | body
//! ```
//!
//! [`Frame`] has the services a home needs to find an interface, to have a
//! tunnel to it and to take part in routing. The frames of KNX IP Secure are
//! recognised, not read. Sources are the public KNX specification (3/8/1 to
//! 3/8/5) and xknx 3.15.0 (`xknx/knxip/`, MIT).

use crate::address::IndividualAddress;
use crate::error::{KnxError, Result};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

/// Where interfaces listen, and routers with them.
pub const KNXIP_PORT: u16 = 3671;
/// The group all interfaces and routers listen to.
pub const KNXIP_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 23, 12);

const HEAD: usize = 6;
const VERSION: u8 = 0x10;

const SEARCH_REQUEST: u16 = 0x0201;
const SEARCH_RESPONSE: u16 = 0x0202;
const DESCRIPTION_REQUEST: u16 = 0x0203;
const DESCRIPTION_RESPONSE: u16 = 0x0204;
const CONNECT_REQUEST: u16 = 0x0205;
const CONNECT_RESPONSE: u16 = 0x0206;
const CONNECTION_STATE_REQUEST: u16 = 0x0207;
const CONNECTION_STATE_RESPONSE: u16 = 0x0208;
const DISCONNECT_REQUEST: u16 = 0x0209;
const DISCONNECT_RESPONSE: u16 = 0x020A;
const SEARCH_REQUEST_EXTENDED: u16 = 0x020B;
const SEARCH_RESPONSE_EXTENDED: u16 = 0x020C;
const TUNNELLING_REQUEST: u16 = 0x0420;
const TUNNELLING_ACK: u16 = 0x0421;
const ROUTING_INDICATION: u16 = 0x0530;
const ROUTING_LOST_MESSAGE: u16 = 0x0531;
const ROUTING_BUSY: u16 = 0x0532;
/// All services of KNX IP Secure begin with this byte.
const SECURE_FAMILY: u16 = 0x09;

/// A tunnel on the link layer: group telegrams both ways.
const TUNNEL: [u8; 4] = [0x04, 0x04, 0x02, 0x00];
/// What a device says about itself.
const DEVICE_BLOCK: u8 = 0x01;
const DEVICE_BLOCK_LENGTH: usize = 54;
const SERVICES_BLOCK: u8 = 0x02;
const SECURED_BLOCK: u8 = 0x06;
const TUNNELS_BLOCK: u8 = 0x07;
/// Asks for the four blocks above.
const WANTED_BLOCKS: [u8; 6] = [
    0x06,
    0x04,
    DEVICE_BLOCK,
    SERVICES_BLOCK,
    SECURED_BLOCK,
    TUNNELS_BLOCK,
];

/// Where a side wants to be answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    pub transport: Transport,
    pub address: SocketAddrV4,
}

/// How frames travel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Udp,
    Tcp,
}

impl Endpoint {
    /// "To where this came from", for a hub behind a router that changes
    /// addresses.
    pub const ROUTE_BACK: Self = Self {
        transport: Transport::Udp,
        address: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0),
    };
    /// Through the connection this came through.
    pub const TCP: Self = Self {
        transport: Transport::Tcp,
        address: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0),
    };

    #[must_use]
    pub const fn udp(ip: Ipv4Addr, port: u16) -> Self {
        Self {
            transport: Transport::Udp,
            address: SocketAddrV4::new(ip, port),
        }
    }

    /// Whether there is no address in it, so that the answer goes to where the
    /// question came from.
    #[must_use]
    pub const fn is_route_back(&self) -> bool {
        self.address.ip().is_unspecified()
    }
}

/// How an interface has taken a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Fine,
    /// It has no connection with this number.
    NoSuchConnection,
    /// It does not offer this kind of connection.
    ConnectionType,
    /// All its connections are taken.
    NoMoreConnections,
    /// Its address on the bus is used by somebody else.
    NoMoreUniqueConnections,
    /// It has lost the bus.
    BusConnection,
    /// It does not let this client in.
    NotAllowed,
    /// Any other error, by its number.
    Other(u8),
}

impl Status {
    const fn code(self) -> u8 {
        match self {
            Self::Fine => 0x00,
            Self::NoSuchConnection => 0x21,
            Self::ConnectionType => 0x22,
            Self::NoMoreConnections => 0x24,
            Self::NoMoreUniqueConnections => 0x25,
            Self::BusConnection => 0x27,
            Self::NotAllowed => 0x28,
            Self::Other(code) => code,
        }
    }

    const fn from_code(code: u8) -> Self {
        match code {
            0x00 => Self::Fine,
            0x21 => Self::NoSuchConnection,
            0x22 => Self::ConnectionType,
            0x24 => Self::NoMoreConnections,
            0x25 => Self::NoMoreUniqueConnections,
            0x27 => Self::BusConnection,
            0x28 => Self::NotAllowed,
            other => Self::Other(other),
        }
    }
}

/// A group of services an interface can offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Core,
    DeviceManagement,
    Tunnelling,
    Routing,
    Security,
    /// Any other, by its number.
    Other(u8),
}

impl Family {
    const fn code(self) -> u8 {
        match self {
            Self::Core => 0x02,
            Self::DeviceManagement => 0x03,
            Self::Tunnelling => 0x04,
            Self::Routing => 0x05,
            Self::Security => 0x09,
            Self::Other(code) => code,
        }
    }

    const fn from_code(code: u8) -> Self {
        match code {
            0x02 => Self::Core,
            0x03 => Self::DeviceManagement,
            0x04 => Self::Tunnelling,
            0x05 => Self::Routing,
            0x09 => Self::Security,
            other => Self::Other(other),
        }
    }
}

/// How many tunnels an interface has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tunnels {
    pub all: usize,
    /// Those that nobody uses.
    pub free: usize,
}

/// What an interface says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Description {
    /// The name the installer has given it.
    pub name: String,
    /// Its own address on the bus.
    pub address: Option<IndividualAddress>,
    pub serial: String,
    /// Its MAC address, with colons.
    pub mac: String,
    /// What it offers, each with its version.
    pub services: Vec<(Family, u8)>,
    /// What it offers only to those who have a key.
    pub secured: Vec<(Family, u8)>,
    /// Its tunnels, if it says so: older interfaces do not.
    pub tunnels: Option<Tunnels>,
}

impl Description {
    #[must_use]
    pub fn offers(&self, family: Family) -> bool {
        self.services.iter().any(|(offered, _)| *offered == family)
    }

    /// Whether `family` is only for those who have a key (KNX IP Secure).
    #[must_use]
    pub fn wants_key_for(&self, family: Family) -> bool {
        self.secured.iter().any(|(secured, _)| *secured == family)
    }

    fn encode(&self) -> Result<Vec<u8>> {
        let mut body = vec![DEVICE_BLOCK_LENGTH as u8, DEVICE_BLOCK, 0x02, 0x00];
        let address = self.address.unwrap_or(IndividualAddress::from_raw(0));
        body.extend(address.to_bytes());
        body.extend([0x00, 0x00]);
        body.extend(hex::<6>(&self.serial)?);
        body.extend(KNXIP_GROUP.octets());
        body.extend(hex::<6>(&self.mac.replace(':', ""))?);
        let mut name: Vec<u8> = self
            .name
            .chars()
            .map(|c| u8::try_from(c).unwrap_or(b'?'))
            .collect();
        name.resize(30, 0);
        body.extend(name);
        for (kind, services) in [
            (SERVICES_BLOCK, &self.services),
            (SECURED_BLOCK, &self.secured),
        ] {
            if services.is_empty() {
                continue;
            }
            let length = u8::try_from(2 + 2 * services.len()).map_err(|_| too_long())?;
            body.extend([length, kind]);
            for (family, version) in services {
                body.extend([family.code(), *version]);
            }
        }
        if let Some(Tunnels { all, free }) = self.tunnels {
            let length = u8::try_from(4 + 4 * all).map_err(|_| too_long())?;
            body.extend([length, TUNNELS_BLOCK, 0x00, 0xF8]);
            for number in 0..all {
                let place = u8::try_from(number).map_err(|_| too_long())?;
                body.extend([0x11, place, 0x00, 0x06 | u8::from(number < free)]);
            }
        }
        Ok(body)
    }

    fn decode(mut body: &[u8]) -> Result<Self> {
        let mut description = Self::default();
        while let [length, kind, ..] = body {
            let length = usize::from(*length);
            if length < 2 {
                return Err(broken("a block without a length"));
            }
            let block = body
                .get(2..length)
                .ok_or_else(|| broken("a block that is cut off"))?;
            match *kind {
                DEVICE_BLOCK if length == DEVICE_BLOCK_LENGTH => description.device(block),
                DEVICE_BLOCK => return Err(broken("a description of another length")),
                SERVICES_BLOCK => description.services = families(block),
                SECURED_BLOCK => description.secured = families(block),
                TUNNELS_BLOCK => {
                    let tunnels = block.get(2..).unwrap_or_default().chunks_exact(4);
                    // The lowest bit says that nobody has it, the third one
                    // that it can be used at all.
                    let is_free = |tunnel: &&[u8]| tunnel[3] & 0b101 == 0b101;
                    description.tunnels = Some(Tunnels {
                        all: tunnels.len(),
                        free: tunnels.filter(is_free).count(),
                    });
                }
                _ => {}
            }
            body = &body[length..];
        }
        Ok(description)
    }

    /// The block of the device: 52 bytes, checked by the caller.
    fn device(&mut self, block: &[u8]) {
        self.address = Some(IndividualAddress::from_bytes([block[2], block[3]]));
        let hex = |part: &[u8]| -> Vec<String> {
            part.iter().map(|byte| format!("{byte:02x}")).collect()
        };
        self.serial = hex(&block[6..12]).concat();
        self.mac = hex(&block[16..22]).join(":");
        // Latin-1, in which every byte is a character.
        let name = block[22..].iter().take_while(|byte| **byte != 0);
        self.name = name.map(|byte| char::from(*byte)).collect();
    }
}

fn families(block: &[u8]) -> Vec<(Family, u8)> {
    let pairs = block.chunks_exact(2);
    pairs
        .map(|pair| (Family::from_code(pair[0]), pair[1]))
        .collect()
}

/// The `N` bytes written in `text`, all of them 0 if there is no text.
fn hex<const N: usize>(text: &str) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    if text.is_empty() {
        return Ok(bytes);
    }
    let wrong = || KnxError::Conversion(format!("`{text}` is not {N} bytes"));
    if text.len() != 2 * N || !text.is_ascii() {
        return Err(wrong());
    }
    for (place, byte) in bytes.iter_mut().enumerate() {
        let digits = &text[2 * place..2 * place + 2];
        *byte = u8::from_str_radix(digits, 16).map_err(|_| wrong())?;
    }
    Ok(bytes)
}

/// A frame between the hub and an interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// Which interfaces are there?
    SearchRequest {
        answer_to: Endpoint,
    },
    /// The same, and what each of them wants a key for.
    SearchRequestExtended {
        answer_to: Endpoint,
    },
    /// One is here, for a [`Frame::SearchRequest`].
    SearchResponse {
        control: Endpoint,
        description: Description,
    },
    /// The same for a [`Frame::SearchRequestExtended`].
    SearchResponseExtended {
        control: Endpoint,
        description: Description,
    },
    /// Who are you?
    DescriptionRequest {
        answer_to: Endpoint,
    },
    DescriptionResponse(Description),
    /// A tunnel, please.
    ConnectRequest {
        control: Endpoint,
        data: Endpoint,
    },
    /// The tunnel, if `status` is fine: its number, where telegrams go, and
    /// the address the hub has on the bus.
    ConnectResponse {
        channel: u8,
        status: Status,
        data: Option<(Endpoint, IndividualAddress)>,
    },
    /// Is the tunnel still there?
    ConnectionStateRequest {
        channel: u8,
        control: Endpoint,
    },
    ConnectionStateResponse {
        channel: u8,
        status: Status,
    },
    /// The tunnel ends.
    DisconnectRequest {
        channel: u8,
        control: Endpoint,
    },
    DisconnectResponse {
        channel: u8,
        status: Status,
    },
    /// A telegram through a tunnel (see [`crate::cemi`]).
    TunnellingRequest {
        channel: u8,
        sequence: u8,
        cemi: Vec<u8>,
    },
    /// It has arrived.
    TunnellingAck {
        channel: u8,
        sequence: u8,
        status: Status,
    },
    /// A telegram for everybody.
    RoutingIndication {
        cemi: Vec<u8>,
    },
    /// A router was too slow and has lost so many telegrams.
    RoutingLostMessage {
        lost: u16,
    },
    /// A router needs a pause.
    RoutingBusy {
        wait: Duration,
        control: u16,
    },
    /// Something of KNX IP Secure, which nobody here can read.
    Secured,
}

impl Frame {
    /// The bytes of the frame.
    ///
    /// # Errors
    /// The frame would be longer than a frame can be, or it is
    /// [`Frame::Secured`].
    pub fn encode(&self) -> Result<Vec<u8>> {
        let (service, mut body) = match self.encode_setup()? {
            Some(parts) => parts,
            None => self.encode_telegram()?,
        };
        let length = u16::try_from(HEAD + body.len()).map_err(|_| too_long())?;
        let mut frame = vec![HEAD as u8, VERSION];
        frame.extend(service.to_be_bytes());
        frame.extend(length.to_be_bytes());
        frame.append(&mut body);
        Ok(frame)
    }

    /// The service and the body of a frame that finds, makes or ends a
    /// connection.
    fn encode_setup(&self) -> Result<Option<(u16, Vec<u8>)>> {
        let mut body = Vec::new();
        let service = match self {
            Self::SearchRequest { answer_to } => {
                body.extend(endpoint(*answer_to));
                SEARCH_REQUEST
            }
            Self::SearchRequestExtended { answer_to } => {
                body.extend(endpoint(*answer_to));
                body.extend(WANTED_BLOCKS);
                SEARCH_REQUEST_EXTENDED
            }
            Self::SearchResponse {
                control,
                description,
            } => {
                body.extend(endpoint(*control));
                body.extend(description.encode()?);
                SEARCH_RESPONSE
            }
            Self::SearchResponseExtended {
                control,
                description,
            } => {
                body.extend(endpoint(*control));
                body.extend(description.encode()?);
                SEARCH_RESPONSE_EXTENDED
            }
            Self::DescriptionRequest { answer_to } => {
                body.extend(endpoint(*answer_to));
                DESCRIPTION_REQUEST
            }
            Self::DescriptionResponse(description) => {
                body.extend(description.encode()?);
                DESCRIPTION_RESPONSE
            }
            Self::ConnectRequest { control, data } => {
                body.extend(endpoint(*control));
                body.extend(endpoint(*data));
                body.extend(TUNNEL);
                CONNECT_REQUEST
            }
            Self::ConnectResponse {
                channel,
                status,
                data,
            } => {
                body.extend([*channel, status.code()]);
                if let Some((data, address)) = data {
                    body.extend(endpoint(*data));
                    body.extend([0x04, 0x04]);
                    body.extend(address.to_bytes());
                }
                CONNECT_RESPONSE
            }
            Self::ConnectionStateRequest { channel, control } => {
                body.extend([*channel, 0]);
                body.extend(endpoint(*control));
                CONNECTION_STATE_REQUEST
            }
            Self::ConnectionStateResponse { channel, status } => {
                body.extend([*channel, status.code()]);
                CONNECTION_STATE_RESPONSE
            }
            Self::DisconnectRequest { channel, control } => {
                body.extend([*channel, 0]);
                body.extend(endpoint(*control));
                DISCONNECT_REQUEST
            }
            Self::DisconnectResponse { channel, status } => {
                body.extend([*channel, status.code()]);
                DISCONNECT_RESPONSE
            }
            _ => return Ok(None),
        };
        Ok(Some((service, body)))
    }

    /// The same of a frame that is about a telegram.
    fn encode_telegram(&self) -> Result<(u16, Vec<u8>)> {
        let mut body = Vec::new();
        let service = match self {
            Self::TunnellingRequest {
                channel,
                sequence,
                cemi,
            } => {
                body.extend([4, *channel, *sequence, 0]);
                body.extend(cemi);
                TUNNELLING_REQUEST
            }
            Self::TunnellingAck {
                channel,
                sequence,
                status,
            } => {
                body.extend([4, *channel, *sequence, status.code()]);
                TUNNELLING_ACK
            }
            Self::RoutingIndication { cemi } => {
                body.extend(cemi);
                ROUTING_INDICATION
            }
            Self::RoutingLostMessage { lost } => {
                body.extend([4, 0]);
                body.extend(lost.to_be_bytes());
                ROUTING_LOST_MESSAGE
            }
            Self::RoutingBusy { wait, control } => {
                let wait = u16::try_from(wait.as_millis()).unwrap_or(u16::MAX);
                body.extend([6, 0]);
                body.extend(wait.to_be_bytes());
                body.extend(control.to_be_bytes());
                ROUTING_BUSY
            }
            _ => return Err(broken("a secured frame cannot be made")),
        };
        Ok((service, body))
    }

    /// How long the frame is that `stream` starts with, or `None` if there is
    /// too little of it to know.
    ///
    /// # Errors
    /// No frame starts here.
    pub fn length(stream: &[u8]) -> Result<Option<usize>> {
        let [head, version, _, _, high, low, ..] = stream else {
            return Ok(None);
        };
        let length = usize::from(u16::from_be_bytes([*high, *low]));
        if usize::from(*head) != HEAD || *version != VERSION || length < HEAD {
            return Err(broken("another protocol"));
        }
        Ok(Some(length))
    }

    /// Read the frame that `bytes` begin with. What stands behind it is passed
    /// over.
    ///
    /// # Errors
    /// The frame is broken, or of a service that is not in [`Frame`].
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let length = Self::length(bytes)?;
        let frame = length.and_then(|length| bytes.get(..length));
        let frame = frame.ok_or_else(|| broken("a frame that is cut off"))?;
        let service = u16::from_be_bytes([frame[2], frame[3]]);
        let body = &frame[HEAD..];
        Self::decode_setup(service, body)?.map_or_else(|| Self::decode_telegram(service, body), Ok)
    }

    fn decode_setup(service: u16, body: &[u8]) -> Result<Option<Self>> {
        let two = || match body {
            [channel, status, ..] => Ok((*channel, Status::from_code(*status))),
            _ => Err(broken("a frame that is cut off")),
        };
        Ok(Some(match service {
            SEARCH_REQUEST => Self::SearchRequest {
                answer_to: read_endpoint(body)?,
            },
            SEARCH_REQUEST_EXTENDED => Self::SearchRequestExtended {
                answer_to: read_endpoint(body)?,
            },
            SEARCH_RESPONSE => Self::SearchResponse {
                control: read_endpoint(body)?,
                description: Description::decode(&body[ENDPOINT..])?,
            },
            SEARCH_RESPONSE_EXTENDED => Self::SearchResponseExtended {
                control: read_endpoint(body)?,
                description: Description::decode(&body[ENDPOINT..])?,
            },
            DESCRIPTION_REQUEST => Self::DescriptionRequest {
                answer_to: read_endpoint(body)?,
            },
            DESCRIPTION_RESPONSE => Self::DescriptionResponse(Description::decode(body)?),
            CONNECT_REQUEST => {
                let control = read_endpoint(body)?;
                let data = read_endpoint(&body[ENDPOINT..])?;
                if body[2 * ENDPOINT..] != TUNNEL {
                    return Err(broken("another kind of connection"));
                }
                Self::ConnectRequest { control, data }
            }
            CONNECT_RESPONSE => {
                let (channel, status) = two()?;
                // What stands behind a refusal means nothing.
                let data = if status == Status::Fine {
                    let rest = &body[2..];
                    let data = read_endpoint(rest)?;
                    let [0x04, 0x04, high, low] = rest[ENDPOINT..] else {
                        return Err(broken("a tunnel without an address"));
                    };
                    Some((data, IndividualAddress::from_bytes([high, low])))
                } else {
                    None
                };
                Self::ConnectResponse {
                    channel,
                    status,
                    data,
                }
            }
            CONNECTION_STATE_REQUEST => Self::ConnectionStateRequest {
                channel: two()?.0,
                control: read_endpoint(&body[2..])?,
            },
            CONNECTION_STATE_RESPONSE => {
                let (channel, status) = two()?;
                Self::ConnectionStateResponse { channel, status }
            }
            DISCONNECT_REQUEST => Self::DisconnectRequest {
                channel: two()?.0,
                control: read_endpoint(&body[2..])?,
            },
            DISCONNECT_RESPONSE => {
                let (channel, status) = two()?;
                Self::DisconnectResponse { channel, status }
            }
            _ => return Ok(None),
        }))
    }

    fn decode_telegram(service: u16, body: &[u8]) -> Result<Self> {
        let short = || broken("a frame that is cut off");
        Ok(match service {
            TUNNELLING_REQUEST => match body {
                [4, channel, sequence, _, cemi @ ..] => Self::TunnellingRequest {
                    channel: *channel,
                    sequence: *sequence,
                    cemi: cemi.to_vec(),
                },
                _ => return Err(short()),
            },
            TUNNELLING_ACK => match body {
                [4, channel, sequence, status] => Self::TunnellingAck {
                    channel: *channel,
                    sequence: *sequence,
                    status: Status::from_code(*status),
                },
                _ => return Err(short()),
            },
            ROUTING_INDICATION => Self::RoutingIndication {
                cemi: body.to_vec(),
            },
            ROUTING_LOST_MESSAGE => match body {
                [4, _, high, low] => Self::RoutingLostMessage {
                    lost: u16::from_be_bytes([*high, *low]),
                },
                _ => return Err(short()),
            },
            ROUTING_BUSY => match body {
                [6, _, high, low, c1, c2] => Self::RoutingBusy {
                    wait: Duration::from_millis(u16::from_be_bytes([*high, *low]).into()),
                    control: u16::from_be_bytes([*c1, *c2]),
                },
                _ => return Err(short()),
            },
            other if other >> 8 == SECURE_FAMILY => Self::Secured,
            other => {
                return Err(KnxError::Frame(format!(
                    "a frame of the service {other:#06x}"
                )));
            }
        })
    }
}

/// How long an [`Endpoint`] is in a frame.
const ENDPOINT: usize = 8;

fn endpoint(endpoint: Endpoint) -> [u8; ENDPOINT] {
    let transport = match endpoint.transport {
        Transport::Udp => 0x01,
        Transport::Tcp => 0x02,
    };
    let [a, b, c, d] = endpoint.address.ip().octets();
    let [high, low] = endpoint.address.port().to_be_bytes();
    [ENDPOINT as u8, transport, a, b, c, d, high, low]
}

fn read_endpoint(body: &[u8]) -> Result<Endpoint> {
    let [8, transport, a, b, c, d, high, low, ..] = body else {
        return Err(broken("an address that is cut off"));
    };
    let transport = match transport {
        0x01 => Transport::Udp,
        0x02 => Transport::Tcp,
        _ => return Err(broken("an address of another kind")),
    };
    let port = u16::from_be_bytes([*high, *low]);
    Ok(Endpoint {
        transport,
        address: SocketAddrV4::new(Ipv4Addr::new(*a, *b, *c, *d), port),
    })
}

fn broken(what: &str) -> KnxError {
    KnxError::Frame(what.to_owned())
}

fn too_long() -> KnxError {
    broken("more than a frame can hold")
}
