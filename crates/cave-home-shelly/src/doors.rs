// SPDX-License-Identifier: Apache-2.0
//! Where devices find the hub: the messages of the first generation, and the
//! calls of battery sensors of all others.

use crate::adapter::Shared;
use crate::config::Changes;
use crate::gen1::coap;
use crate::gen2::known::mac_in;
use crate::gen2::line::Line;
use crate::keeper::Keeper;
use crate::places::News;
use crate::{Address, LOG};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream, UdpSocket, lookup_host};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

/// The address for messages to everybody.
const EVERYBODY: Ipv4Addr = Ipv4Addr::new(224, 0, 1, 187);

/// The most a message has.
const MESSAGE: usize = 64 * 1024;

/// How many devices call at the same moment, and how many may find the hub by
/// themselves.
const CALLS: usize = 64;
const VISITORS: usize = 64;

/// After something that went wrong at a door itself.
const PAUSE: Duration = Duration::from_millis(200);

/// Where devices of the first generation tell of changes.
pub struct Ear {
    socket: UdpSocket,
}

impl Ear {
    pub fn open(changes: &Changes) -> io::Result<Self> {
        let socket = std::net::UdpSocket::bind(changes.listen)?;
        socket.set_nonblocking(true)?;
        if changes.listen.is_ipv4() {
            let anywhere = [Ipv4Addr::UNSPECIFIED];
            let networks: &[Ipv4Addr] = if changes.networks.is_empty() {
                &anywhere
            } else {
                &changes.networks
            };
            for network in networks {
                if let Err(error) = socket.join_multicast_v4(&EVERYBODY, network) {
                    tracing::warn!(
                        target: LOG,
                        "older Shelly devices are asked for their state: messages to everybody in \
                         the house do not arrive here ({error})"
                    );
                }
            }
        }
        Ok(Self {
            socket: UdpSocket::from_std(socket)?,
        })
    }

    pub fn address(&self) -> Option<SocketAddr> {
        self.socket.local_addr().ok()
    }

    /// Ask the device at `address` to say how it is. The answer comes like
    /// everything else it says, if it comes.
    pub async fn ask(&self, address: &Address, port: u16) {
        let Ok(mut found) = lookup_host((address.host(), port)).await else {
            return;
        };
        if let Some(place) = found.find(SocketAddr::is_ipv4) {
            let _ = self.socket.send_to(coap::QUESTION, place).await;
        }
    }

    /// Pass on what the devices say, until `stopped` says something.
    pub async fn listen(&self, shared: &Shared, mut stopped: watch::Receiver<()>) {
        let mut message = vec![0; MESSAGE];
        loop {
            let heard = tokio::select! {
                biased;
                _ = stopped.changed() => return,
                heard = self.socket.recv_from(&mut message) => heard,
            };
            let Ok((length, from)) = heard else {
                // Somebody was not there to take a question.
                tokio::task::yield_now().await;
                continue;
            };
            let said = message.get(..length).and_then(coap::read);
            if let Some(said) = said {
                shared.places.told(said, from.ip());
            }
        }
    }
}

/// Take a listener for the calls of battery sensors.
pub fn listener(address: SocketAddr) -> io::Result<TcpListener> {
    let listener = std::net::TcpListener::bind(address)?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

/// Take the calls of battery sensors until `stopped` says something, and look
/// after those that nobody has told the hub about.
pub async fn receive(listener: TcpListener, shared: Arc<Shared>, mut stopped: watch::Receiver<()>) {
    let calls = Arc::new(Semaphore::new(CALLS));
    let visitors = Arc::new(Semaphore::new(VISITORS));
    let mut callers = JoinSet::new();
    loop {
        let stream = tokio::select! {
            biased;
            _ = stopped.changed() => break,
            Some(_) = callers.join_next() => continue,
            taken = listener.accept() => taken,
        };
        let Ok((stream, _)) = stream else {
            sleep(PAUSE).await;
            continue;
        };
        // One too many: it calls again.
        let Ok(place) = calls.clone().try_acquire_owned() else {
            continue;
        };
        let (shared, visitors, stopped) = (shared.clone(), visitors.clone(), stopped.clone());
        callers.spawn(async move {
            let called = greet(stream, &shared).await;
            drop(place);
            if let Some(visitor) = called {
                if let Ok(_place) = visitors.try_acquire_owned() {
                    visitor.run(stopped).await;
                }
            }
        });
    }
    drop(listener);
    // Those who look after a device end by themselves, and take it out of the
    // home. The others have nothing to lose.
    let _ = timeout(PAUSE * 10, async {
        while callers.join_next().await.is_some() {}
    })
    .await;
}

/// Find out who calls, and pass the line on. Returns somebody new to look
/// after a device that nobody looks after yet.
async fn greet(stream: TcpStream, shared: &Arc<Shared>) -> Option<Keeper> {
    let within = shared.pace.answer;
    let mut line = Line::accept(stream, within).await?;
    // It says how it is as soon as it is there.
    let (name, said) = timeout(within, line.next()).await.ok()??;
    let mac = mac_in(&name?)?;
    let line = Box::new(line);
    if let Some(owner) = shared.places.owner(&mac) {
        // Somebody busy will hear of it next time.
        let _ = owner.try_send(News::Called(line, said));
        return None;
    }
    Some(Keeper::of_visitor(shared.clone(), mac, line, said))
}
