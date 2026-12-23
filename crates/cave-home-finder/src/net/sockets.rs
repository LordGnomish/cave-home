// SPDX-License-Identifier: Apache-2.0
//! The sockets in one network.
//!
//! mDNS and SSDP have one port each that every program of a computer shares.
//! What is sent to a group reaches all of them; what is sent to this computer
//! alone reaches only one. So on Linux the sockets here belong to the group
//! and not to the address of the computer: they never take a message that is
//! for avahi, systemd-resolved or somebody else.

use super::Link;
use crate::dns::LARGEST_MESSAGE;
use crate::ports::Ports;
use crate::{knx, ssdp, unifi};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

const MDNS_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_V6: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);

/// Messages of mDNS say with this that they did not pass a router (RFC 6762,
/// 11).
const MDNS_HOPS: u32 = 255;
/// Searching goes one router further than the home, at most (`UPnP` device
/// architecture 1.1, 1.3.2).
const SEARCH_HOPS: u32 = 2;

/// On which way something came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Mdns,
    /// A device has announced itself over SSDP.
    Announcement,
    /// A device has answered to a search.
    Answer,
}

/// Something that came from the network.
#[derive(Debug)]
pub struct Heard {
    pub link: u32,
    pub way: Way,
    pub from: IpAddr,
    pub bytes: Vec<u8>,
}

/// The sockets of one network, and the tasks that listen at them. They end
/// when this is dropped.
#[derive(Debug)]
pub struct Sockets {
    link: Link,
    ports: Ports,
    mdns_v4: Option<Arc<UdpSocket>>,
    mdns_v6: Option<Arc<UdpSocket>>,
    announcements: Option<Arc<UdpSocket>>,
    search: Option<Arc<UdpSocket>>,
    ears: JoinSet<()>,
    heard: mpsc::Sender<Heard>,
}

impl Sockets {
    pub fn new(link: Link, ports: Ports, heard: mpsc::Sender<Heard>) -> Self {
        Self {
            link,
            ports,
            mdns_v4: None,
            mdns_v6: None,
            announcements: None,
            search: None,
            ears: JoinSet::new(),
            heard,
        }
    }

    pub const fn link(&self) -> &Link {
        &self.link
    }

    /// The computer has other addresses there, without a change for the
    /// sockets.
    pub fn set_link(&mut self, link: Link) {
        self.link = link;
    }

    /// The first IPv4 address of this computer there.
    fn own(link: &Link) -> Option<Ipv4Addr> {
        link.nets.iter().find_map(|net| match net.address {
            IpAddr::V4(own) => Some(own),
            IpAddr::V6(_) => None,
        })
    }

    fn has_v6(link: &Link) -> bool {
        link.nets.iter().any(|net| net.address.is_ipv6())
    }

    /// Whether the sockets are still right for the network as it is now. An
    /// IPv6 address that comes or goes makes no difference to them.
    pub fn fit(&self, link: &Link) -> bool {
        self.link.name == link.name
            && Self::own(&self.link) == Self::own(link)
            && Self::has_v6(&self.link) == Self::has_v6(link)
    }

    /// Open what is not open yet, and say what does not work.
    pub fn open(&mut self) -> Result<(), io::Error> {
        let mut result = Ok(());
        let mut open = |socket: io::Result<Socket>| match socket.and_then(to_tokio) {
            Ok(socket) => Some(socket),
            Err(error) => {
                result = Err(error);
                None
            }
        };
        let number = self.link.number;
        let ports = self.ports;
        let mut new = Vec::new();
        if let Some(own) = Self::own(&self.link) {
            if self.mdns_v4.is_none() {
                self.mdns_v4 = open(group_v4(MDNS_V4, ports.mdns, own, MDNS_HOPS));
                new.push((Way::Mdns, self.mdns_v4.clone()));
            }
            if self.announcements.is_none() {
                self.announcements = open(group_v4(*ssdp::GROUP.ip(), ports.ssdp, own, 1));
                new.push((Way::Announcement, self.announcements.clone()));
            }
            if self.search.is_none() {
                self.search = open(search(own));
                new.push((Way::Answer, self.search.clone()));
            }
        }
        if Self::has_v6(&self.link) && self.mdns_v6.is_none() {
            self.mdns_v6 = open(group_v6(ports.mdns, number));
            new.push((Way::Mdns, self.mdns_v6.clone()));
        }
        for (way, socket) in new {
            if let Some(socket) = socket {
                let port = (way == Way::Mdns).then_some(ports.mdns);
                let heard = self.heard.clone();
                self.ears.spawn(listen(socket, number, way, port, heard));
            }
        }
        result
    }

    /// Ask with mDNS.
    pub async fn ask(&self, bytes: &[u8]) {
        let port = self.ports.mdns;
        if let Some(socket) = &self.mdns_v4 {
            self.send(socket, bytes, (MDNS_V4, port).into()).await;
        }
        if let Some(socket) = &self.mdns_v6 {
            let group = SocketAddrV6::new(MDNS_V6, port, 0, self.link.number);
            self.send(socket, bytes, group.into()).await;
        }
    }

    /// Search with SSDP, for KNX gateways and for `UniFi` devices.
    pub async fn search(&self) {
        let Some(socket) = &self.search else {
            return;
        };
        let to = |group: SocketAddrV4, port| SocketAddr::from((*group.ip(), port));
        let ports = self.ports;
        self.send(socket, &ssdp::search(), to(ssdp::GROUP, ports.ssdp))
            .await;
        if let Ok(SocketAddr::V4(own)) = socket.local_addr() {
            self.send(socket, &knx::search(own), to(knx::GROUP, ports.knx))
                .await;
        }
        for question in unifi::SEARCH {
            let everybody = SocketAddr::from((Ipv4Addr::BROADCAST, ports.unifi));
            for target in [to(unifi::GROUP, ports.unifi), everybody] {
                self.send(socket, &question, target).await;
            }
        }
    }

    async fn send(&self, socket: &UdpSocket, bytes: &[u8], target: SocketAddr) {
        // A network can go at any moment; the next look at the networks says
        // so. A question that was lost is asked again in the next round.
        if let Err(error) = socket.send_to(bytes, target).await {
            tracing::debug!(network = %self.link.name, %target, %error, "not sent");
        }
    }
}

fn to_tokio(socket: Socket) -> io::Result<Arc<UdpSocket>> {
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket.into()).map(Arc::new)
}

fn shared(domain: Domain) -> io::Result<Socket> {
    let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    // Elsewhere sharing a port has a name of its own.
    #[cfg(not(target_os = "linux"))]
    socket.set_reuse_port(true)?;
    Ok(socket)
}

/// A socket that hears a group in the network of `own`, and speaks to it.
fn group_v4(group: Ipv4Addr, port: u16, own: Ipv4Addr, hops: u32) -> io::Result<Socket> {
    let socket = shared(Domain::IPV4)?;
    let at = if cfg!(target_os = "linux") {
        group
    } else {
        Ipv4Addr::UNSPECIFIED
    };
    // Only what comes in this network, not what comes for the group in others.
    #[cfg(target_os = "linux")]
    socket.set_multicast_all_v4(false)?;
    socket.bind(&SockAddr::from(SocketAddrV4::new(at, port)))?;
    socket.join_multicast_v4(&group, &own)?;
    socket.set_multicast_if_v4(&own)?;
    socket.set_multicast_ttl_v4(hops)?;
    socket.set_multicast_loop_v4(true)?;
    Ok(socket)
}

fn group_v6(port: u16, link: u32) -> io::Result<Socket> {
    let socket = shared(Domain::IPV6)?;
    socket.set_only_v6(true)?;
    let at = if cfg!(target_os = "linux") {
        SocketAddrV6::new(MDNS_V6, port, 0, link)
    } else {
        SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, port, 0, 0)
    };
    #[cfg(target_os = "linux")]
    socket.set_multicast_all_v6(false)?;
    socket.bind(&SockAddr::from(at))?;
    socket.join_multicast_v6(&MDNS_V6, link)?;
    socket.set_multicast_if_v6(link)?;
    socket.set_multicast_hops_v6(MDNS_HOPS)?;
    socket.set_multicast_loop_v6(true)?;
    Ok(socket)
}

/// A socket of our own, to which devices answer.
fn search(own: Ipv4Addr) -> io::Result<Socket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_broadcast(true)?;
    socket.bind(&SockAddr::from(SocketAddrV4::new(own, 0)))?;
    socket.set_multicast_if_v4(&own)?;
    socket.set_multicast_ttl_v4(SEARCH_HOPS)?;
    Ok(socket)
}

/// Pass on what comes, from `port` only if there is one, until nobody wants
/// it any more.
async fn listen(
    socket: Arc<UdpSocket>,
    link: u32,
    way: Way,
    port: Option<u16>,
    heard: mpsc::Sender<Heard>,
) {
    // One byte more, to see that a message is too large.
    let mut buffer = vec![0; LARGEST_MESSAGE + 1];
    loop {
        let (length, from) = match socket.recv_from(&mut buffer).await {
            Ok(received) => received,
            Err(_) if heard.is_closed() => return,
            Err(_) => {
                // The network is away, or somebody could not be reached.
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        if length > LARGEST_MESSAGE || port.is_some_and(|port| port != from.port()) {
            continue;
        }
        let one = Heard {
            link,
            way,
            from: from.ip(),
            bytes: buffer.get(..length).unwrap_or_default().to_vec(),
        };
        // When too much comes at once, some of it is lost, as it can be on
        // the way.
        if matches!(
            heard.try_send(one),
            Err(mpsc::error::TrySendError::Closed(_))
        ) {
            return;
        }
    }
}
