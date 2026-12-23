// SPDX-License-Identifier: Apache-2.0
//! Finding devices in the network of the home (Matter core specification, 4.3).
//!
//! A device that wants to be added says so under `_matterc._udp`, and one that
//! belongs to a home under `_matter._tcp`, with a name made of the home and of
//! its own number. [`Network::local`] listens to that all the time, so a device
//! that comes back somewhere else is noticed when it says so.

use crate::codes::SetupCode;
use crate::error::{MatterError, Result};
use crate::session::Timing;
use mdns_sd::{IfKind, ResolvedService, ScopedIp, ServiceDaemon, ServiceEvent};
use parking_lot::Mutex;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::{IpAddr, SocketAddr, SocketAddrV6};
use std::sync::Arc;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// How many devices of each kind are kept. Everybody in the network can say
/// that he is one.
const MOST: usize = 1024;

/// How many milliseconds are believed that a device has to be waited for.
const SLOWEST: u32 = 5000;

/// What a device can say about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// It waits for somebody who adds it to a home.
    Waiting,
    /// It belongs to a home.
    Member,
}

impl Kind {
    const ALL: [Self; 2] = [Self::Waiting, Self::Member];

    pub(crate) const fn service(self) -> &'static str {
        match self {
            Self::Waiting => "_matterc._udp.local.",
            Self::Member => "_matter._tcp.local.",
        }
    }
}

/// A device that has said that it is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    /// What it calls itself in the network.
    pub instance: String,
    pub addresses: Vec<SocketAddr>,
    /// What else it says, by name.
    pub text: BTreeMap<String, String>,
}

impl Announcement {
    fn number(&self, name: &str) -> Option<u32> {
        self.text.get(name)?.parse().ok()
    }

    /// How fast it answers (4.3.4). Everybody can say this. When there is a
    /// session, the device says it once more itself.
    #[must_use]
    pub fn timing(&self) -> Timing {
        let known = Timing::default();
        let number = |name, known: u32| self.number(name).unwrap_or(known).min(SLOWEST);
        Timing {
            idle_ms: number("SII", known.idle_ms),
            active_ms: number("SAI", known.active_ms),
            threshold_ms: u16::try_from(number("SAT", known.threshold_ms.into()))
                .unwrap_or(known.threshold_ms),
        }
    }

    /// Its addresses, those first that are most likely to work: one that is
    /// good for more than one cable before one that is not.
    #[must_use]
    pub fn in_order(&self) -> Vec<SocketAddr> {
        let mut addresses = self.addresses.clone();
        addresses.sort_by_key(|address| match address.ip() {
            // Private addresses (`fc00::/7`) and local ones (`fe80::/10`).
            IpAddr::V6(ip) if ip.segments()[0] & 0xFFC0 == 0xFE80 => 3,
            IpAddr::V6(ip) if ip.segments()[0] & 0xFE00 == 0xFC00 => 1,
            IpAddr::V6(_) => 0,
            IpAddr::V4(_) => 2,
        });
        addresses
    }

    /// Whether this can be the device `code` belongs to, and wants to be added
    /// (4.3.1).
    fn fits(&self, code: &SetupCode) -> bool {
        let is_open = self.number("CM").is_some_and(|mode| mode != 0);
        let number = self
            .number("D")
            .and_then(|number| u16::try_from(number).ok());
        let is_it = number.is_some_and(|number| code.discriminator.matches(number));
        let maker = |(maker, product): (u16, u16)| {
            let Some(own) = self.text.get("VP") else {
                return true;
            };
            let (own_maker, own_product) = own.split_once('+').unwrap_or((own, ""));
            own_maker == maker.to_string()
                && (own_product.is_empty() || own_product == product.to_string())
        };
        is_open && is_it && code.maker.is_none_or(maker)
    }
}

type Seen = BTreeMap<(Kind, String), Announcement>;

/// The devices that are in the network now. A clone is the same one.
#[derive(Clone)]
pub struct Network {
    seen: Arc<watch::Sender<Seen>>,
    /// The names of the members that are kept, in capitals, if not all are.
    only: Arc<Mutex<Option<BTreeSet<String>>>>,
    /// Kept for as long as somebody asks for devices.
    looking: Option<Arc<Looking>>,
}

/// Whoever listens to the network. It ends with the last clone.
struct Looking {
    daemon: ServiceDaemon,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Looking {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        // It ends by itself some time later if there is too much to do now.
        let _ = self.daemon.shutdown();
    }
}

impl fmt::Debug for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.seen.borrow().keys()).finish()
    }
}

impl Network {
    /// One that nobody listens to: what is in it is said with
    /// [`announce`](Self::announce). For tests, and for a program that finds
    /// devices in its own way.
    #[must_use]
    pub fn by_hand() -> Self {
        Self {
            seen: Arc::new(watch::Sender::new(Seen::new())),
            only: Arc::default(),
            looking: None,
        }
    }

    /// All networks this computer is in.
    ///
    /// # Errors
    /// Nobody can listen to them.
    pub fn local() -> Result<Self> {
        Self::listen(None)
    }

    /// One of the networks this computer is in.
    ///
    /// # Errors
    /// Nobody can listen to it.
    pub fn on(interface: IfKind) -> Result<Self> {
        Self::listen(Some(interface))
    }

    fn listen(only: Option<IfKind>) -> Result<Self> {
        let failed = |error: mdns_sd::Error| MatterError::Transport(error.to_string());
        let daemon = ServiceDaemon::new().map_err(failed)?;
        if let Some(interface) = only {
            daemon.disable_interface(IfKind::All).map_err(failed)?;
            daemon.enable_interface(interface).map_err(failed)?;
        }
        let mut network = Self::by_hand();
        let mut looking = Looking {
            daemon,
            tasks: Vec::new(),
        };
        for kind in Kind::ALL {
            let events = looking.daemon.browse(kind.service()).map_err(failed)?;
            let seen = network.clone();
            looking.tasks.push(tokio::spawn(async move {
                while let Ok(event) = events.recv_async().await {
                    match event {
                        ServiceEvent::ServiceResolved(service) => {
                            seen.announce(kind, announcement(&service));
                        }
                        ServiceEvent::ServiceRemoved(_, name) => {
                            seen.is_gone(kind, instance(&name));
                        }
                        _ => {}
                    }
                }
            }));
        }
        network.looking = Some(Arc::new(looking));
        Ok(network)
    }

    /// A device has said that it is there.
    pub fn announce(&self, kind: Kind, device: Announcement) {
        let name = device.instance.to_ascii_uppercase();
        let is_kept = |only: &BTreeSet<String>| only.contains(&name);
        if kind == Kind::Waiting || self.only.lock().as_ref().is_none_or(is_kept) {
            put(&self.seen, kind, device);
        }
    }

    /// Keep only the members with these names from now on, and those that
    /// [`keep`](Self::keep) adds. Everybody can announce others, and a device
    /// has a name for each home it is in.
    pub fn keep_only(&self, instances: impl IntoIterator<Item = String>) {
        let only = instances.into_iter().map(|name| name.to_ascii_uppercase());
        let only: BTreeSet<String> = only.collect();
        *self.only.lock() = Some(only.clone());
        self.seen.send_if_modified(|seen| {
            let before = seen.len();
            seen.retain(|(kind, name), _| *kind == Kind::Waiting || only.contains(name));
            seen.len() != before
        });
    }

    /// Keep the member `instance` as well, from before it announces itself.
    pub fn keep(&self, instance: &str) {
        if let Some(only) = &mut *self.only.lock() {
            only.insert(instance.to_ascii_uppercase());
        }
    }

    /// Nobody wants to know any more where the member `instance` is.
    pub fn let_go(&self, instance: &str) {
        if let Some(only) = &mut *self.only.lock() {
            only.remove(&instance.to_ascii_uppercase());
            remove(&self.seen, Kind::Member, instance);
        }
    }

    /// A device has said that it is not there any more.
    pub fn is_gone(&self, kind: Kind, instance: &str) {
        remove(&self.seen, kind, instance);
    }

    /// The devices that wait to be added and that `code` can belong to.
    #[must_use]
    pub fn waiting(&self, code: &SetupCode) -> Vec<Announcement> {
        self.seen
            .borrow()
            .iter()
            .filter(|((kind, _), device)| *kind == Kind::Waiting && device.fits(code))
            .map(|(_, device)| device.clone())
            .collect()
    }

    /// The device that is called `instance` and belongs to a home.
    #[must_use]
    pub fn member(&self, instance: &str) -> Option<Announcement> {
        let key = (Kind::Member, instance.to_ascii_uppercase());
        self.seen.borrow().get(&key).cloned()
    }

    /// Resolves whenever something has changed.
    #[must_use]
    pub fn changes(&self) -> watch::Receiver<BTreeMap<(Kind, String), Announcement>> {
        self.seen.subscribe()
    }
}

/// The names of devices are the same in small letters and in capitals.
fn put(seen: &watch::Sender<Seen>, kind: Kind, device: Announcement) {
    let key = (kind, device.instance.to_ascii_uppercase());
    seen.send_if_modified(|seen| {
        let is_full = !seen.contains_key(&key)
            && seen.keys().filter(|(other, _)| *other == kind).count() >= MOST;
        if is_full || device.addresses.is_empty() || seen.get(&key) == Some(&device) {
            return false;
        }
        seen.insert(key, device);
        true
    });
}

fn remove(seen: &watch::Sender<Seen>, kind: Kind, instance: &str) {
    let key = (kind, instance.to_ascii_uppercase());
    seen.send_if_modified(|seen| seen.remove(&key).is_some());
}

/// The first part of the name of a service.
fn instance(name: &str) -> &str {
    name.split_once("._").map_or(name, |(instance, _)| instance)
}

fn announcement(service: &ResolvedService) -> Announcement {
    let address = |ip: &ScopedIp| match ip {
        ScopedIp::V6(ip) => {
            // An address that is good for one cable needs to know which one.
            let scope = ip.scope_id().index;
            SocketAddrV6::new(*ip.addr(), service.port, 0, scope).into()
        }
        ip => SocketAddr::new(ip.to_ip_addr(), service.port),
    };
    let mut addresses: Vec<_> = service.addresses.iter().map(address).collect();
    addresses.sort_unstable();
    let text = service.txt_properties.iter();
    Announcement {
        instance: instance(&service.fullname).to_owned(),
        addresses,
        text: text
            .map(|one| (one.key().to_owned(), one.val_str().to_owned()))
            .collect(),
    }
}
