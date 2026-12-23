// SPDX-License-Identifier: Apache-2.0
//! Which interfaces there are in the network, and what one says about itself.

use super::socket::{own_address, reach};
use crate::knxip::{Description, Endpoint, Family, Frame};
use socket2::SockRef;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::{Instant, timeout_at};

/// An interface or a router that has answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Where to ask it for a tunnel.
    pub address: SocketAddrV4,
    pub description: Description,
}

/// A socket for questions to `peer`, and where to answer them.
async fn asker(peer: SocketAddrV4) -> io::Result<(UdpSocket, Endpoint)> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    reach(&SockRef::from(&socket))?;
    let own = own_address(peer).await?;
    let port = socket.local_addr()?.port();
    Ok((socket, Endpoint::udp(own, port)))
}

async fn say(socket: &UdpSocket, frame: Frame, to: SocketAddrV4) -> io::Result<()> {
    let bytes = frame.encode().map_err(io::Error::other)?;
    socket.send_to(&bytes, to).await?;
    Ok(())
}

/// The next frame that comes before `end`, and who has sent it.
async fn hear(socket: &UdpSocket, end: Instant) -> io::Result<Option<(Frame, SocketAddrV4)>> {
    let mut buffer = [0; 2048];
    loop {
        let Ok(heard) = timeout_at(end, socket.recv_from(&mut buffer)).await else {
            return Ok(None);
        };
        let (length, from) = heard?;
        if let (Ok(frame), SocketAddr::V4(from)) = (Frame::decode(&buffer[..length]), from) {
            return Ok(Some((frame, from)));
        }
    }
}

/// Ask everybody at `group` who is there, usually
/// [`KNXIP_GROUP`](crate::knxip::KNXIP_GROUP) with
/// [`KNXIP_PORT`](crate::knxip::KNXIP_PORT), and hear the answers for
/// `patience`: three seconds are usual.
///
/// # Errors
/// The network of the hub does not work.
pub async fn search(group: SocketAddrV4, patience: Duration) -> io::Result<Vec<Found>> {
    let (socket, answer_to) = asker(group).await?;
    say(&socket, Frame::SearchRequest { answer_to }, group).await?;
    // Older ones do not know this one. It brings what wants a key.
    say(&socket, Frame::SearchRequestExtended { answer_to }, group).await?;
    let end = Instant::now() + patience;
    let mut found: Vec<(Found, bool)> = Vec::new();
    while let Some((frame, from)) = hear(&socket, end).await? {
        let (control, description, is_full) = match frame {
            Frame::SearchResponse {
                control,
                description,
            } => (control, description, false),
            Frame::SearchResponseExtended {
                control,
                description,
            } => (control, description, true),
            _ => continue,
        };
        let address = if control.is_route_back() {
            from
        } else {
            control.address
        };
        let new = Found {
            address,
            description,
        };
        match found.iter_mut().find(|(known, _)| known.address == address) {
            Some(known) if is_full && !known.1 => *known = (new, true),
            Some(_) => {}
            None => found.push((new, is_full)),
        }
    }
    Ok(found.into_iter().map(|(found, _)| found).collect())
}

/// Ask the interface at `interface` who it is. `None` if it does not answer
/// within `patience`.
///
/// # Errors
/// The network of the hub does not work.
pub async fn describe(
    interface: SocketAddrV4,
    patience: Duration,
) -> io::Result<Option<Description>> {
    let (socket, answer_to) = asker(interface).await?;
    say(&socket, Frame::DescriptionRequest { answer_to }, interface).await?;
    let mut end = Instant::now() + patience;
    let mut known = None;
    while let Some((frame, from)) = hear(&socket, end).await? {
        if from.ip() != interface.ip() {
            continue;
        }
        match frame {
            Frame::DescriptionResponse(description) if known.is_none() => {
                // From the second version on it also says what wants a key,
                // and only if it is asked in another way.
                let is_newer = description
                    .services
                    .iter()
                    .any(|(family, version)| *family == Family::Core && *version >= 2);
                known = Some(description);
                if !is_newer {
                    break;
                }
                let request = Frame::SearchRequestExtended { answer_to };
                say(&socket, request, interface).await?;
                end = Instant::now() + patience;
            }
            Frame::SearchResponseExtended { description, .. } => {
                known = Some(description);
                break;
            }
            _ => {}
        }
    }
    Ok(known)
}
