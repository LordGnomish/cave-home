// SPDX-License-Identifier: Apache-2.0
//! The sockets below a tunnel and below routing.

use super::routing::Routing;
use super::tunnel::{News, Out, Tunnel};
use super::{LineConfig, Trouble, Way};
use crate::GroupTelegram;
use crate::knxip::{Endpoint, Frame};
use socket2::{Domain, Protocol, SockRef, Socket as RawSocket, Type};
use std::collections::VecDeque;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpStream, UdpSocket, lookup_host};
use tokio::time::{Instant, sleep_until, timeout};

/// The longest datagram that is read. A frame of KNXnet/IP is a few hundred
/// bytes at most.
const DATAGRAM: usize = 2048;
/// Over how many routers of the network a frame of routing may go: the value
/// the specification sets.
const HOPS: u32 = 16;

/// A socket and the rules for what goes through it.
pub struct Link {
    socket: Socket,
    talk: Talk,
}

enum Talk {
    Tunnel(Box<Tunnel>),
    Routing(Box<Routing>),
}

enum Socket {
    Udp {
        socket: UdpSocket,
        /// Where frames go that have no other place.
        peer: SocketAddrV4,
        /// Whether everybody is heard, or only the one at `peer`.
        hears_all: bool,
        buffer: Vec<u8>,
    },
    Tcp {
        read: OwnedReadHalf,
        write: OwnedWriteHalf,
        /// What has come and is not a whole frame yet.
        inbox: Vec<u8>,
        /// What the network has not taken yet.
        outbox: Vec<u8>,
    },
}

/// What a step has brought.
enum Brought {
    Nothing,
    Frame(Frame),
    Broken(Trouble),
}

fn network(error: &io::Error) -> Trouble {
    Trouble::Network(error.to_string())
}

/// The address of `host` in the network. KNXnet/IP knows IPv4 only.
pub async fn resolve(host: &str, port: u16) -> Result<SocketAddrV4, Trouble> {
    let found = lookup_host((host, port)).await;
    let mut addresses = found.map_err(|_| Trouble::NoSuchName)?;
    addresses
        .find_map(|address| match address {
            SocketAddr::V4(address) => Some(address),
            SocketAddr::V6(_) => None,
        })
        .ok_or(Trouble::NoSuchName)
}

/// The address the hub has for somebody at `peer`.
pub async fn own_address(peer: SocketAddrV4) -> io::Result<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    // For UDP this sends nothing: it only asks the system for the way.
    socket.connect(peer).await?;
    match socket.local_addr()?.ip() {
        IpAddr::V4(address) => Ok(address),
        IpAddr::V6(_) => Err(io::Error::other("no IPv4 address")),
    }
}

/// A number from 0 to 1. The standard library makes the seed of its hash maps
/// by lot, which is as much chance as a pause needs.
fn lot() -> f64 {
    let drawn = RandomState::new().hash_one(0_u8) >> 32;
    drawn as f64 / f64::from(u32::MAX)
}

impl Link {
    /// Make the socket, and ask for the tunnel if it is one.
    pub async fn open(config: LineConfig) -> Result<Self, Trouble> {
        let LineConfig { way, times } = config;
        let link = match way {
            Way::Udp {
                host,
                port,
                route_back,
            } => {
                let peer = resolve(&host, port).await?;
                let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await;
                let socket = socket.map_err(|error| network(&error))?;
                let own = if route_back {
                    Endpoint::ROUTE_BACK
                } else {
                    let ip = own_address(peer).await.map_err(|error| network(&error))?;
                    let port = socket.local_addr().map_err(|error| network(&error))?.port();
                    Endpoint::udp(ip, port)
                };
                Self {
                    socket: Socket::Udp {
                        socket,
                        peer,
                        hears_all: false,
                        buffer: vec![0; DATAGRAM],
                    },
                    talk: Talk::Tunnel(Box::new(Tunnel::new(own, times, Instant::now()))),
                }
            }
            Way::Tcp { host, port } => {
                let peer = resolve(&host, port).await?;
                let connected = timeout(times.answer, TcpStream::connect(peer)).await;
                // Whether it refuses or says nothing: there is no interface.
                let stream = connected
                    .map_err(|_| Trouble::NoAnswer)?
                    .map_err(|_| Trouble::NoAnswer)?;
                stream.set_nodelay(true).map_err(|error| network(&error))?;
                let (read, write) = stream.into_split();
                Self {
                    socket: Socket::Tcp {
                        read,
                        write,
                        inbox: Vec::new(),
                        outbox: Vec::new(),
                    },
                    talk: Talk::Tunnel(Box::new(Tunnel::new(Endpoint::TCP, times, Instant::now()))),
                }
            }
            Way::Routing {
                group,
                port,
                local,
                address,
            } => {
                let peer = SocketAddrV4::new(group, port);
                let socket = join(peer, local).map_err(|error| network(&error))?;
                let mut routing = Routing::new(lot);
                routing.news.push_back(News::Open(address));
                Self {
                    socket: Socket::Udp {
                        socket,
                        peer,
                        hears_all: true,
                        buffer: vec![0; DATAGRAM],
                    },
                    talk: Talk::Routing(Box::new(routing)),
                }
            }
        };
        Ok(link)
    }

    pub fn send(&mut self, ticket: u64, telegram: GroupTelegram) {
        let now = Instant::now();
        match &mut self.talk {
            Talk::Tunnel(tunnel) => tunnel.send(ticket, telegram, now),
            Talk::Routing(routing) => routing.send(ticket, telegram, now),
        }
    }

    /// What has happened. In routing a telegram is sent when the network has
    /// taken it, so there is no news before that.
    pub fn news(&mut self) -> Option<News> {
        match &mut self.talk {
            Talk::Routing(routing) if !routing.out.is_empty() => None,
            talk => talk.queues().1.pop_front(),
        }
    }

    pub fn close(&mut self) {
        match &mut self.talk {
            Talk::Tunnel(tunnel) => tunnel.close(Instant::now()),
            Talk::Routing(routing) => routing.news.push_back(News::Over),
        }
    }

    /// Send what is left without waiting: a goodbye, before the socket goes.
    pub fn say_the_rest(&mut self) {
        let (out, _) = self.talk.queues();
        for Out { frame, to } in out.drain(..) {
            let bytes = frame.encode().unwrap_or_default();
            // If the network does not take it, nobody hears it anyway.
            let _ = match &self.socket {
                Socket::Udp { socket, peer, .. } => {
                    socket.try_send_to(&bytes, to.unwrap_or(*peer).into())
                }
                Socket::Tcp { write, outbox, .. } if outbox.is_empty() => write.try_write(&bytes),
                Socket::Tcp { .. } => return,
            };
        }
    }

    /// Wait until something happens, and do what follows from it. Nothing gets
    /// lost when this is dropped before it is done.
    pub async fn step(&mut self) {
        let next_at = self.talk.next_at();
        let time = async {
            match next_at {
                Some(at) => sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        // An interface can have its telegrams come from another address.
        let other = match &self.talk {
            Talk::Tunnel(tunnel) => tunnel.data.map(|data| *data.ip()),
            Talk::Routing(_) => None,
        };
        let (out, _) = self.talk.queues();
        let brought = self.socket.step(out, other, time).await;
        let now = Instant::now();
        match brought {
            Brought::Nothing => {}
            Brought::Frame(frame) => match &mut self.talk {
                Talk::Tunnel(tunnel) => tunnel.hear(frame, now),
                Talk::Routing(routing) => routing.hear(frame, now),
            },
            Brought::Broken(trouble) => {
                match &mut self.talk {
                    Talk::Tunnel(tunnel) => tunnel.broken(trouble),
                    Talk::Routing(routing) => routing.broken(trouble),
                }
                return;
            }
        }
        // The time goes by also while there is a lot to hear.
        if next_at.is_some_and(|at| at <= now) {
            match &mut self.talk {
                Talk::Tunnel(tunnel) => tunnel.due(now),
                Talk::Routing(routing) => routing.due(now),
            }
        }
    }
}

impl Talk {
    const fn queues(&mut self) -> (&mut VecDeque<Out>, &mut VecDeque<News>) {
        match self {
            Self::Tunnel(tunnel) => (&mut tunnel.out, &mut tunnel.news),
            Self::Routing(routing) => (&mut routing.out, &mut routing.news),
        }
    }

    fn next_at(&self) -> Option<Instant> {
        match self {
            Self::Tunnel(tunnel) => tunnel.next_at(),
            Self::Routing(routing) => routing.next_at(),
        }
    }
}

impl Socket {
    /// Send one of `out`, hear a frame from the peer or from `other`, or wait
    /// for `time`, whatever comes first.
    async fn step(
        &mut self,
        out: &mut VecDeque<Out>,
        other: Option<Ipv4Addr>,
        time: impl Future<Output = ()>,
    ) -> Brought {
        match self {
            Self::Udp {
                socket,
                peer,
                hears_all,
                buffer,
            } => {
                let next = out.front();
                let to = next.and_then(|out| out.to).unwrap_or(*peer);
                // Nothing is made here that cannot be written.
                let bytes = next.map(|out| out.frame.encode().unwrap_or_default());
                tokio::select! {
                    sent = socket.send_to(bytes.as_deref().unwrap_or_default(), to),
                        if bytes.is_some() =>
                    {
                        out.pop_front();
                        sent.map_or_else(|error| Brought::Broken(network(&error)), |_| Brought::Nothing)
                    }
                    heard = socket.recv_from(buffer) => match heard {
                        Ok((length, from)) => {
                            let from = Some(from.ip());
                            let is_meant = *hears_all
                                || from == Some(IpAddr::V4(*peer.ip()))
                                || from == other.map(IpAddr::V4);
                            // A broken datagram is none.
                            let frame = Frame::decode(&buffer[..length]).ok();
                            frame.filter(|_| is_meant).map_or(Brought::Nothing, Brought::Frame)
                        }
                        Err(error) => Brought::Broken(network(&error)),
                    },
                    () = time => Brought::Nothing,
                }
            }
            Self::Tcp {
                read,
                write,
                inbox,
                outbox,
            } => {
                for Out { frame, .. } in out.drain(..) {
                    outbox.extend(frame.encode().unwrap_or_default());
                }
                match next_frame(inbox) {
                    Ok(None) => {}
                    Ok(Some(frame)) => return Brought::Frame(frame),
                    Err(trouble) => return Brought::Broken(trouble),
                }
                let mut buffer = [0; DATAGRAM];
                tokio::select! {
                    written = write.write(outbox), if !outbox.is_empty() => match written {
                        Ok(length) if length > 0 => {
                            outbox.drain(..length);
                            Brought::Nothing
                        }
                        _ => Brought::Broken(Trouble::Ended),
                    },
                    heard = read.read(&mut buffer) => match heard {
                        Ok(length) if length > 0 => {
                            inbox.extend_from_slice(&buffer[..length]);
                            Brought::Nothing
                        }
                        _ => Brought::Broken(Trouble::Ended),
                    },
                    () = time => Brought::Nothing,
                }
            }
        }
    }
}

/// Take the first frame out of `inbox` that is there as a whole. One that
/// cannot be read is passed over: what comes after it can be.
fn next_frame(inbox: &mut Vec<u8>) -> Result<Option<Frame>, Trouble> {
    loop {
        let length = Frame::length(inbox).map_err(|_| Trouble::OutOfStep)?;
        let Some(length) = length.filter(|length| *length <= inbox.len()) else {
            return Ok(None);
        };
        let frame: Vec<u8> = inbox.drain(..length).collect();
        if let Ok(frame) = Frame::decode(&frame) {
            return Ok(Some(frame));
        }
    }
}

/// A socket in the group of `group`, together with everybody else on this
/// computer who is in it.
fn join(group: SocketAddrV4, local: Option<Ipv4Addr>) -> io::Result<UdpSocket> {
    let socket = RawSocket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    // Bound to the group itself, it hears nothing that is meant for the hub
    // alone.
    socket.bind(&SocketAddr::V4(group).into())?;
    let local = local.unwrap_or(Ipv4Addr::UNSPECIFIED);
    socket.join_multicast_v4(group.ip(), &local)?;
    if !local.is_unspecified() {
        socket.set_multicast_if_v4(&local)?;
    }
    // Other programs on this computer are to hear it.
    socket.set_multicast_loop_v4(true)?;
    reach(&SockRef::from(&socket))?;
    UdpSocket::from_std(socket.into())
}

/// Let what goes to a group leave the nearest network.
pub fn reach(socket: &SockRef<'_>) -> io::Result<()> {
    socket.set_multicast_ttl_v4(HOPS)
}
