// SPDX-License-Identifier: Apache-2.0
//! A KNX interface with one tunnel, and the devices on its bus.
//!
//! It keeps to the rules and writes down who does not: over UDP every frame
//! has its number and is acknowledged, one that is not is sent once more, and
//! then the tunnel ends. A test can have it lose and repeat datagrams, answer
//! slowly or not at all.

use crate::support::{TestError, group, within};
use cave_home_knx::cemi::{Cemi, Heard, Message};
use cave_home_knx::knxip::{Description, Endpoint, Family, Frame, Status, Transport};
use cave_home_knx::line::Way;
use cave_home_knx::{GroupService, GroupTelegram, IndividualAddress, Payload};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

const CHANNEL: u8 = 21;
/// The address the hub gets on the bus, and that of the devices.
pub const HUB: &str = "1.1.250";
pub const DEVICE: &str = "1.1.7";
/// How long the interface waits for an ack, as the specification says.
const ACK: Duration = Duration::from_secs(1);

/// Tells the addresses of the interfaces in one program apart.
static NUMBER: AtomicU8 = AtomicU8::new(1);

/// An address of this computer that no other interface has. A hub asks for its interface
/// also when that is gone, and nobody else may answer then. With one address for all of
/// them the interface of another test can have got its port.
fn own_address() -> Ipv4Addr {
    let [.., high, low] = std::process::id().to_be_bytes();
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    Ipv4Addr::new(127, high | 0x80, low, number)
}

/// What a test can have the interface do. The numbers count down.
#[derive(Debug, Default, Clone)]
pub struct Conduct {
    /// So many telegrams of the hub get lost on the way to the interface.
    pub loses_telegrams: usize,
    /// So many acks of the interface get lost.
    pub loses_acks: usize,
    /// So many acks of the hub get lost, so that the interface repeats.
    pub loses_acks_of_the_hub: usize,
    /// So many frames of the interface arrive twice.
    pub says_twice: usize,
    /// The bus takes so long for a telegram.
    pub is_slow: Duration,
    /// It answers a request for a tunnel with this.
    pub refuses: Option<Status>,
    /// It answers nothing at all.
    pub is_silent: bool,
    /// It has a tunnel only for those who have a key.
    pub wants_key: bool,
    /// Nothing on the bus takes what the hub says.
    pub nobody_takes_it: bool,
    /// The same for so many telegrams to a group.
    pub refuses_group: HashMap<String, usize>,
}

/// What is known about the bus, for the interface and for the test.
#[derive(Default)]
struct Bus {
    conduct: Conduct,
    /// What devices answer when they are asked for the value of a group.
    values: HashMap<u16, Payload>,
    /// Devices that do what they are told at the first group, and tell at the
    /// second one what they have done.
    actuators: Vec<(u16, u16)>,
    /// Everything the hub has said on the bus.
    heard: VecDeque<GroupTelegram>,
    /// What the interface has to tell the hub.
    to_say: VecDeque<GroupTelegram>,
    /// The same, already in bytes.
    secured: VecDeque<Vec<u8>>,
    /// The interface ends the tunnel.
    hangs_up: bool,
    is_open: bool,
    /// How often there was a tunnel, and how often somebody asked for one.
    opened: usize,
    asked: usize,
    /// How often the hub has asked whether the tunnel is there.
    heartbeats: usize,
    /// What the hub has done against the rules.
    mistakes: Vec<String>,
}

#[derive(Clone, Default)]
struct Shared {
    bus: Arc<Mutex<Bus>>,
    /// Something for the interface to do.
    work: Arc<Notify>,
    /// Something for the test to see.
    news: Arc<Notify>,
}

impl Shared {
    fn bus(&self) -> MutexGuard<'_, Bus> {
        self.bus.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether one of the times is left that `which` counts.
    fn once(&self, which: fn(&mut Conduct) -> &mut usize) -> bool {
        let count = |bus: &mut Bus| {
            let count = which(&mut bus.conduct);
            std::mem::replace(count, count.saturating_sub(1))
        };
        count(&mut self.bus()) > 0
    }

    fn mistake(&self, what: impl Into<String>) {
        self.bus().mistakes.push(what.into());
    }
}

/// The interface as a test sees it. It is gone when this is dropped.
pub struct Interface {
    pub address: SocketAddrV4,
    transport: Transport,
    shared: Shared,
    running: Vec<JoinHandle<io::Result<()>>>,
}

impl Drop for Interface {
    fn drop(&mut self) {
        for task in &self.running {
            task.abort();
        }
    }
}

const fn v4(address: SocketAddr) -> Result<SocketAddrV4, &'static str> {
    match address {
        SocketAddr::V4(address) => Ok(address),
        SocketAddr::V6(_) => Err("no IPv4 address"),
    }
}

impl Interface {
    pub async fn start(transport: Transport) -> Result<Self, TestError> {
        Self::start_at(transport, SocketAddrV4::new(own_address(), 0)).await
    }

    /// An interface at the same address as one before.
    pub async fn start_at(transport: Transport, address: SocketAddrV4) -> Result<Self, TestError> {
        let shared = Shared::default();
        let (udp, listener) = within("a port that is free for both", async {
            loop {
                if let Ok(sockets) = Self::bind(transport, address).await {
                    return sockets;
                }
                // The one before is not quite gone yet, or a hub speaks from this port.
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        let address = v4(udp.local_addr()?)?;
        let mut running = Vec::new();
        if let Some(listener) = listener {
            let shared = shared.clone();
            running.push(tokio::spawn(async move {
                loop {
                    let (stream, _) = listener.accept().await?;
                    serve(&mut Wire::tcp(stream)?, &shared).await?;
                    shared.bus().is_open = false;
                }
            }));
        }
        let for_udp = shared.clone();
        running.push(tokio::spawn(async move {
            serve(&mut Wire::udp(udp), &for_udp).await
        }));
        Ok(Self {
            address,
            transport,
            shared,
            running,
        })
    }

    /// The sockets at `address`, with the same port for both.
    async fn bind(
        transport: Transport,
        address: SocketAddrV4,
    ) -> io::Result<(UdpSocket, Option<TcpListener>)> {
        let udp = UdpSocket::bind(address).await?;
        let listener = match transport {
            Transport::Udp => None,
            Transport::Tcp => Some(TcpListener::bind(udp.local_addr()?).await?),
        };
        Ok((udp, listener))
    }

    /// How the hub gets to it.
    pub fn way(&self) -> Way {
        let host = self.address.ip().to_string();
        let port = self.address.port();
        match self.transport {
            Transport::Udp => Way::Udp {
                host,
                port,
                route_back: false,
            },
            Transport::Tcp => Way::Tcp { host, port },
        }
    }

    pub fn behaves(&self, change: impl FnOnce(&mut Conduct)) {
        change(&mut self.shared.bus().conduct);
        self.shared.work.notify_one();
    }

    /// A device knows the value of the group `address` and tells who asks.
    pub fn knows(&self, address: &str, value: Payload) -> Result<(), TestError> {
        let address = group(address)?.raw();
        self.shared.bus().values.insert(address, value);
        Ok(())
    }

    /// A device does what it is told at `command` and tells it at `state`.
    pub fn has_actuator(&self, command: &str, state: &str) -> Result<(), TestError> {
        let pair = (group(command)?.raw(), group(state)?.raw());
        self.shared.bus().actuators.push(pair);
        Ok(())
    }

    /// A device writes `value` to the group `address`.
    pub fn says(&self, address: &str, value: Payload) -> Result<(), TestError> {
        self.says_as(DEVICE, address, value)
    }

    /// The same for whoever has the address `source`.
    pub fn says_as(&self, source: &str, address: &str, value: Payload) -> Result<(), TestError> {
        self.tells(source, address, GroupService::Write, value)
    }

    /// Somebody has asked for the value of the group `address`, and a device
    /// answers.
    pub fn answers(&self, address: &str, value: Payload) -> Result<(), TestError> {
        self.tells(DEVICE, address, GroupService::Response, value)
    }

    fn tells(
        &self,
        source: &str,
        address: &str,
        service: GroupService,
        payload: Payload,
    ) -> Result<(), TestError> {
        let telegram = GroupTelegram {
            source: IndividualAddress::parse(source)?,
            destination: group(address)?,
            service,
            payload,
        };
        self.shared.bus().tell(telegram);
        self.shared.work.notify_one();
        Ok(())
    }

    /// A device asks for the value of the group `address`.
    pub fn asks(&self, address: &str) -> Result<(), TestError> {
        let telegram = GroupTelegram::read(IndividualAddress::parse(DEVICE)?, group(address)?);
        self.shared.bus().to_say.push_back(telegram);
        self.shared.work.notify_one();
        Ok(())
    }

    /// A device says something to the group `address` that only those with its
    /// key can read (KNX Data Secure).
    pub fn says_secured(&self, address: &str) -> Result<(), TestError> {
        let [high, low] = group(address)?.to_bytes();
        let frame = [
            0x29, 0x00, 0xbc, 0xe0, 0x11, 0x07, high, low, 0x05, 0x03, 0xf1, 0x10, 0, 0, 0,
        ];
        self.shared.bus().secured.push_back(frame.to_vec());
        self.shared.work.notify_one();
        Ok(())
    }

    /// The interface ends the tunnel.
    pub fn hangs_up(&self) {
        self.shared.bus().hangs_up = true;
        self.shared.work.notify_one();
    }

    /// Wait until `is_so`.
    async fn until<T>(
        &self,
        what: &str,
        is_so: impl Fn(&mut Bus) -> Option<T> + Send + Sync,
    ) -> Result<T, TestError> {
        within(what, async {
            loop {
                let news = self.shared.news.notified();
                let found = is_so(&mut self.shared.bus());
                if let Some(found) = found {
                    return found;
                }
                news.await;
            }
        })
        .await
    }

    /// The next thing the hub has said on the bus, whatever it is.
    pub async fn next(&self) -> Result<GroupTelegram, TestError> {
        self.until("a telegram of the hub", |bus| bus.heard.pop_front())
            .await
    }

    /// The next value the hub has written. What it asks is passed over.
    pub async fn command(&self) -> Result<(String, Payload), TestError> {
        self.until("a command of the hub", |bus| {
            let place = bus
                .heard
                .iter()
                .position(|telegram| telegram.service != GroupService::Read)?;
            let telegram = bus.heard.drain(..=place).next_back()?;
            Some((telegram.destination.to_string(), telegram.payload))
        })
        .await
    }

    /// The groups the hub has asked for until now, and what it has written is
    /// passed over.
    pub fn questions(&self) -> Vec<String> {
        let heard = std::mem::take(&mut self.shared.bus().heard);
        heard
            .into_iter()
            .filter(|telegram| telegram.service == GroupService::Read)
            .map(|telegram| telegram.destination.to_string())
            .collect()
    }

    /// Wait until the hub has asked for `address`.
    pub async fn question(&self, address: &str) -> Result<(), TestError> {
        let address = group(address)?;
        self.until("a question of the hub", |bus| {
            let place = bus.heard.iter().position(|telegram| {
                telegram.service == GroupService::Read && telegram.destination == address
            })?;
            bus.heard.drain(..=place).next_back().map(|_| ())
        })
        .await
    }

    /// Wait until there have been `count` tunnels in all.
    pub async fn opened(&self, count: usize) -> Result<(), TestError> {
        self.until("a tunnel", |bus| (bus.opened >= count).then_some(()))
            .await
    }

    /// Wait until somebody has asked for a tunnel `count` times in all.
    pub async fn asked(&self, count: usize) -> Result<(), TestError> {
        self.until("a request for a tunnel", |bus| {
            (bus.asked >= count).then_some(())
        })
        .await
    }

    pub async fn heartbeats(&self, count: usize) -> Result<(), TestError> {
        self.until("a question for the tunnel", |bus| {
            (bus.heartbeats >= count).then_some(())
        })
        .await
    }

    /// Wait until nobody has the tunnel.
    pub async fn is_free(&self) -> Result<(), TestError> {
        self.until("the end of the tunnel", |bus| (!bus.is_open).then_some(()))
            .await
    }

    /// What the hub has done against the rules.
    pub fn mistakes(&self) -> Vec<String> {
        self.shared.bus().mistakes.clone()
    }
}

impl Bus {
    /// A device has said this: it is what others hear, and what is answered
    /// from now on if somebody answers for this group.
    fn tell(&mut self, telegram: GroupTelegram) {
        if let Some(value) = self.values.get_mut(&telegram.destination.raw()) {
            *value = telegram.payload.clone();
        }
        self.to_say.push_back(telegram);
    }

    /// The hub has said `telegram`, and it is on the bus.
    fn take(&mut self, telegram: GroupTelegram) {
        let source = IndividualAddress::from_raw(0x1107);
        let address = telegram.destination.raw();
        match telegram.service {
            GroupService::Read => {
                if let Some(value) = self.values.get(&address) {
                    self.to_say.push_back(GroupTelegram {
                        source,
                        destination: telegram.destination,
                        service: GroupService::Response,
                        payload: value.clone(),
                    });
                }
            }
            GroupService::Write | GroupService::Response => {
                let states = self.actuators.iter().filter(|(told, _)| *told == address);
                let states: Vec<u16> = states.map(|(_, state)| *state).collect();
                for state in states {
                    self.values.insert(state, telegram.payload.clone());
                    self.tell(GroupTelegram {
                        source,
                        destination: cave_home_knx::GroupAddress::from_raw(state),
                        service: GroupService::Write,
                        payload: telegram.payload.clone(),
                    });
                }
            }
        }
        self.heard.push_back(telegram);
    }
}

/// How frames come and go.
enum Wire {
    Udp(UdpSocket),
    Tcp { stream: TcpStream, inbox: Vec<u8> },
}

impl Wire {
    const fn udp(socket: UdpSocket) -> Self {
        Self::Udp(socket)
    }

    fn tcp(stream: TcpStream) -> io::Result<Self> {
        stream.set_nodelay(true)?;
        Ok(Self::Tcp {
            stream,
            inbox: Vec::new(),
        })
    }

    /// The next frame and who has sent it, `None` at the end of the stream.
    async fn hear(&mut self) -> io::Result<Option<(Frame, Option<SocketAddrV4>)>> {
        let mut buffer = [0; 2048];
        match self {
            Self::Udp(socket) => {
                let (length, from) = socket.recv_from(&mut buffer).await?;
                let frame = Frame::decode(&buffer[..length]).map_err(io::Error::other)?;
                Ok(Some((frame, v4(from).ok())))
            }
            Self::Tcp { stream, inbox } => loop {
                if let Some(length) = Frame::length(inbox).map_err(io::Error::other)? {
                    if length <= inbox.len() {
                        let frame: Vec<u8> = inbox.drain(..length).collect();
                        let frame = Frame::decode(&frame).map_err(io::Error::other)?;
                        return Ok(Some((frame, None)));
                    }
                }
                match stream.read(&mut buffer).await {
                    Ok(length) if length > 0 => inbox.extend_from_slice(&buffer[..length]),
                    _ => return Ok(None),
                }
            },
        }
    }

    async fn say(&mut self, frame: &Frame, to: Option<SocketAddrV4>) -> io::Result<()> {
        let bytes = frame.encode().map_err(io::Error::other)?;
        match self {
            Self::Udp(socket) => match to {
                Some(to) => socket.send_to(&bytes, to).await.map(|_| ()),
                None => Ok(()),
            },
            // In two parts, so that nobody relies on whole frames.
            Self::Tcp { stream, .. } => {
                let (first, second) = bytes.split_at(3);
                let _ = stream.write_all(first).await;
                tokio::task::yield_now().await;
                let _ = stream.write_all(second).await;
                Ok(())
            }
        }
    }
}

/// The tunnel of the interface.
struct Tunnel {
    /// Where the hub wants to be told something.
    control: Option<SocketAddrV4>,
    data: Option<SocketAddrV4>,
    next_in: u8,
    next_out: u8,
    /// What waits to be told.
    queue: VecDeque<Vec<u8>>,
    /// What was told and is not acknowledged.
    told: Option<(Frame, Instant, bool)>,
    /// What the bus is still busy with.
    on_the_way: VecDeque<(Instant, GroupTelegram)>,
}

/// Be an interface on `wire` until it ends.
async fn serve(wire: &mut Wire, shared: &Shared) -> io::Result<()> {
    let is_tcp = matches!(wire, Wire::Tcp { .. });
    let mut tunnel: Option<Tunnel> = None;
    loop {
        if let Some(tunnel) = tunnel.as_mut() {
            work(wire, shared, tunnel, is_tcp).await?;
        }
        if std::mem::take(&mut shared.bus().hangs_up) {
            if let Some(tunnel) = tunnel.take() {
                hang_up(wire, shared, &tunnel).await?;
            }
        }
        let next = tunnel.as_ref().and_then(Tunnel::next_at);
        let time = async {
            match next {
                Some(at) => sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        let heard = tokio::select! {
            heard = wire.hear() => heard?,
            () = time => continue,
            // Only the one that has the tunnel has something to do.
            () = shared.work.notified(), if tunnel.is_some() => continue,
        };
        let Some((frame, from)) = heard else {
            return Ok(());
        };
        if shared.bus().conduct.is_silent {
            continue;
        }
        hear(wire, shared, &mut tunnel, (frame, from), is_tcp).await?;
        shared.news.notify_waiters();
    }
}

impl Tunnel {
    fn next_at(&self) -> Option<Instant> {
        let ack = self.told.as_ref().map(|(_, until, _)| *until);
        let bus = self.on_the_way.front().map(|(at, _)| *at);
        [ack, bus].into_iter().flatten().min()
    }
}

async fn hang_up(wire: &mut Wire, shared: &Shared, tunnel: &Tunnel) -> io::Result<()> {
    let goodbye = Frame::DisconnectRequest {
        channel: CHANNEL,
        control: Endpoint::ROUTE_BACK,
    };
    wire.say(&goodbye, tunnel.control).await?;
    let mut bus = shared.bus();
    bus.is_open = false;
    bus.to_say.clear();
    drop(bus);
    shared.news.notify_waiters();
    Ok(())
}

/// Do what is due.
async fn work(
    wire: &mut Wire,
    shared: &Shared,
    tunnel: &mut Tunnel,
    is_tcp: bool,
) -> io::Result<()> {
    let now = Instant::now();
    while tunnel.on_the_way.front().is_some_and(|(at, _)| *at <= now) {
        let Some((_, telegram)) = tunnel.on_the_way.pop_front() else {
            break;
        };
        let mut confirmation = Cemi::new(Message::Confirmation, telegram.clone());
        {
            let mut bus = shared.bus();
            let refused = &mut bus.conduct.refuses_group;
            let refused = refused.get_mut(&telegram.destination.to_string());
            let is_refused = refused.is_some_and(|count| {
                let is_refused = *count > 0;
                *count = count.saturating_sub(1);
                is_refused
            });
            confirmation.failed = bus.conduct.nobody_takes_it || is_refused;
            if !confirmation.failed {
                bus.take(telegram);
            }
        }
        let confirmation = confirmation.encode().map_err(io::Error::other)?;
        tunnel.queue.push_back(confirmation);
        shared.news.notify_waiters();
    }
    tunnel.queue.extend(shared.bus().secured.drain(..));
    while let Some(telegram) = { shared.bus().to_say.pop_front() } {
        let cemi = Cemi::new(Message::Indication, telegram).encode();
        tunnel.queue.push_back(cemi.map_err(io::Error::other)?);
    }
    if let Some((frame, until, is_repeated)) = tunnel.told.as_mut() {
        if *until <= now {
            if *is_repeated {
                shared.mistake("a frame of the interface was not acknowledged");
                *until = now + ACK;
            } else {
                *is_repeated = true;
                *until = now + ACK;
                let frame = frame.clone();
                wire.say(&frame, tunnel.data).await?;
            }
        }
    }
    while tunnel.told.is_none() {
        let Some(cemi) = tunnel.queue.pop_front() else {
            break;
        };
        let frame = Frame::TunnellingRequest {
            channel: CHANNEL,
            sequence: tunnel.next_out,
            cemi,
        };
        tunnel.next_out = tunnel.next_out.wrapping_add(1);
        wire.say(&frame, tunnel.data).await?;
        if !is_tcp {
            if shared.once(|conduct| &mut conduct.says_twice) {
                wire.say(&frame, tunnel.data).await?;
            }
            tunnel.told = Some((frame, now + ACK, false));
        }
    }
    Ok(())
}

fn description(wants_key: bool) -> Description {
    let services = vec![
        (Family::Core, 2),
        (Family::DeviceManagement, 2),
        (Family::Tunnelling, 2),
    ];
    Description {
        name: "Interface of the test".to_owned(),
        address: Some(IndividualAddress::from_raw(0x1100)),
        serial: "001122334455".to_owned(),
        mac: "00:00:5e:00:53:01".to_owned(),
        secured: if wants_key {
            vec![(Family::Tunnelling, 1)]
        } else {
            Vec::new()
        },
        services,
        tunnels: None,
    }
}

/// The place `endpoint` names, or the one the frame came from.
const fn place(endpoint: Endpoint, from: Option<SocketAddrV4>) -> Option<SocketAddrV4> {
    if endpoint.is_route_back() {
        from
    } else {
        Some(endpoint.address)
    }
}

/// Somebody asks for a tunnel.
async fn connect(
    wire: &mut Wire,
    shared: &Shared,
    (control, data, from): (Endpoint, Endpoint, Option<SocketAddrV4>),
    is_tcp: bool,
) -> io::Result<Option<Tunnel>> {
    let status = {
        let mut bus = shared.bus();
        bus.asked += 1;
        if bus.conduct.wants_key {
            Status::ConnectionType
        } else if bus.is_open {
            Status::NoMoreConnections
        } else {
            bus.conduct.refuses.unwrap_or(Status::Fine)
        }
    };
    let is_fine = status == Status::Fine;
    let own = if is_tcp {
        Endpoint::TCP
    } else {
        Endpoint::ROUTE_BACK
    };
    let answer = Frame::ConnectResponse {
        channel: if is_fine { CHANNEL } else { 0 },
        status,
        data: is_fine.then_some((own, IndividualAddress::from_raw(0x11fa))),
    };
    let mut tunnel = None;
    if is_fine {
        tunnel = Some(Tunnel {
            control: place(control, from),
            data: place(data, from),
            next_in: 0,
            next_out: 0,
            queue: VecDeque::new(),
            told: None,
            on_the_way: VecDeque::new(),
        });
        let mut bus = shared.bus();
        bus.is_open = true;
        bus.opened += 1;
        bus.to_say.clear();
    }
    wire.say(&answer, place(control, from)).await?;
    Ok(tunnel)
}

/// The hub has said something.
async fn hear(
    wire: &mut Wire,
    shared: &Shared,
    tunnel: &mut Option<Tunnel>,
    (frame, from): (Frame, Option<SocketAddrV4>),
    is_tcp: bool,
) -> io::Result<()> {
    let wants_key = shared.bus().conduct.wants_key;
    match frame {
        Frame::DescriptionRequest { answer_to } => {
            // Without the word about the key: that is in the longer answer.
            let answer = Frame::DescriptionResponse(description(false));
            wire.say(&answer, place(answer_to, from)).await
        }
        Frame::SearchRequest { answer_to } | Frame::SearchRequestExtended { answer_to } => {
            let is_extended = matches!(frame, Frame::SearchRequestExtended { .. });
            let control = Endpoint::ROUTE_BACK;
            let answer = if is_extended {
                Frame::SearchResponseExtended {
                    control,
                    description: description(wants_key),
                }
            } else {
                Frame::SearchResponse {
                    control,
                    description: description(false),
                }
            };
            wire.say(&answer, place(answer_to, from)).await
        }
        Frame::ConnectRequest { control, data } => {
            *tunnel = connect(wire, shared, (control, data, from), is_tcp)
                .await?
                .or_else(|| tunnel.take());
            Ok(())
        }
        Frame::ConnectionStateRequest { channel, control } => {
            shared.bus().heartbeats += 1;
            let status = if channel == CHANNEL && tunnel.is_some() {
                Status::Fine
            } else {
                Status::NoSuchConnection
            };
            let answer = Frame::ConnectionStateResponse { channel, status };
            wire.say(&answer, place(control, from)).await
        }
        Frame::DisconnectRequest { channel, control } => {
            if channel == CHANNEL && tunnel.take().is_some() {
                shared.bus().is_open = false;
            }
            let answer = Frame::DisconnectResponse {
                channel,
                status: Status::Fine,
            };
            wire.say(&answer, place(control, from)).await
        }
        Frame::DisconnectResponse { .. } => Ok(()),
        Frame::TunnellingRequest {
            channel,
            sequence,
            cemi,
        } => match tunnel.as_mut().filter(|_| channel == CHANNEL) {
            Some(tunnel) => take(wire, shared, tunnel, (sequence, &cemi), is_tcp).await,
            // One that was under way when the tunnel ended is no mistake.
            None => Ok(()),
        },
        Frame::TunnellingAck {
            sequence, status, ..
        } => {
            if is_tcp {
                shared.mistake("an ack over TCP");
            }
            if status != Status::Fine {
                shared.mistake("an ack with an error");
            }
            if shared.once(|conduct| &mut conduct.loses_acks_of_the_hub) {
                return Ok(());
            }
            if let Some(tunnel) = tunnel {
                let is_it = matches!(
                    &tunnel.told,
                    Some((Frame::TunnellingRequest { sequence: told, .. }, _, _)) if *told == sequence
                );
                if is_it {
                    tunnel.told = None;
                }
            }
            Ok(())
        }
        other => {
            shared.mistake(format!("a frame nobody expects: {other:?}"));
            Ok(())
        }
    }
}

/// The hub has a telegram for the bus.
async fn take(
    wire: &mut Wire,
    shared: &Shared,
    tunnel: &mut Tunnel,
    (sequence, cemi): (u8, &[u8]),
    is_tcp: bool,
) -> io::Result<()> {
    if !is_tcp && shared.once(|conduct| &mut conduct.loses_telegrams) {
        return Ok(());
    }
    let is_new = sequence == tunnel.next_in;
    if !is_new && (is_tcp || sequence != tunnel.next_in.wrapping_sub(1)) {
        shared.mistake(format!("frame {sequence} instead of {}", tunnel.next_in));
        return Ok(());
    }
    if !is_tcp && !shared.once(|conduct| &mut conduct.loses_acks) {
        let ack = Frame::TunnellingAck {
            channel: CHANNEL,
            sequence,
            status: Status::Fine,
        };
        wire.say(&ack, tunnel.data).await?;
    }
    if !is_new {
        return Ok(());
    }
    tunnel.next_in = tunnel.next_in.wrapping_add(1);
    if !tunnel.on_the_way.is_empty() {
        shared.mistake("a telegram before the one before was on the bus");
    }
    match Cemi::decode(cemi) {
        Ok(Heard::Group(cemi)) if cemi.message == Message::Request => {
            if cemi.telegram.source.to_string() != HUB {
                shared.mistake(format!("a telegram from {}", cemi.telegram.source));
            }
            let slow = shared.bus().conduct.is_slow;
            let at = Instant::now() + slow;
            tunnel.on_the_way.push_back((at, cemi.telegram));
        }
        other => shared.mistake(format!("no request for a group: {other:?}")),
    }
    Ok(())
}
