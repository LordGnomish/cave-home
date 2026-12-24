// SPDX-License-Identifier: Apache-2.0
//! Asking for services with mDNS and listening to what announces itself
//! (RFC 6762 and 6763), without a socket and without a clock: messages and the
//! time come from outside.
//!
//! It asks for all services in one message, says what it knows already, and
//! doubles its pauses up to an hour. Between two rounds it asks for a single
//! service when a device there has not been heard for most of its time.
//!
//! In two points it is not a resolver but a list of what is there:
//!
//! - An address, a port and a text are remembered after their time is over, as
//!   long as the device itself is there, and asked for with the next round.
//!   They are often valid for two minutes only; asking for them for ever would
//!   be two questions a minute for a home where nothing happens.
//! - A device is there for ten minutes at least, if it does not say goodbye.

mod link;

use crate::dns::{Data, LARGEST_MESSAGE, Message, Name, Txt, kind, questions, resolving};
use crate::net::Net;
use crate::pace::Pace;
use fastrand::Rng;
use link::Link;
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// The most devices that are remembered in one network. A home with a thousand
/// of them exists hardly anywhere.
const MOST: usize = 1000;
/// The most of them that one sender can have announced. A router that repeats
/// what it hears in another network has many.
const MOST_OF_ONE: usize = 500;
/// The most messages that are sent into one network at a time.
const MOST_MESSAGES: usize = 12;

/// A service that is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    /// As in `_hue._tcp`.
    pub service: &'static str,
    /// What the name of a device begins with, in small letters; empty for all.
    pub names: &'static [&'static str],
}

impl Wanted {
    fn wants(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.names.is_empty() || self.names.iter().any(|begin| name.starts_with(begin))
    }
}

/// A device that has said where one of its services is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announced {
    pub service: &'static str,
    /// What it calls itself.
    pub name: String,
    /// The name of the computer it runs on, as in `hue.local`.
    pub host: String,
    pub port: u16,
    pub txt: Txt,
    /// The best one first. Never empty.
    pub addresses: Vec<SocketAddr>,
    /// The network it was heard in.
    pub link: u32,
    /// When it was heard last.
    pub heard: Instant,
}

/// What is known of the services in all networks.
#[derive(Debug)]
pub struct Listener {
    wanted: Vec<(Wanted, Name)>,
    links: BTreeMap<u32, Link>,
    away: Duration,
    random: Rng,
}

impl Listener {
    /// `away` is how long a network can be away before its devices are
    /// forgotten.
    pub fn new(wanted: Vec<Wanted>, away: Duration) -> Self {
        let wanted = wanted
            .into_iter()
            .map(|wanted| (wanted, Name::of(&format!("{}.local", wanted.service))))
            .collect();
        Self {
            wanted,
            links: BTreeMap::new(),
            away,
            random: Rng::new(),
        }
    }

    /// A network is there, or there again, or this computer has other
    /// addresses in it.
    pub fn link_came(&mut self, link: u32, nets: &[Net], now: Instant) {
        let pace = Pace::new(
            Duration::from_secs(1),
            Duration::from_secs(3600),
            now,
            &mut self.random,
        );
        self.links
            .entry(link)
            .or_insert_with(|| Link::new(link, pace.clone()))
            .is_back(nets.to_vec(), pace);
    }

    /// This computer has these addresses there now. Nothing begins again.
    pub fn link_has(&mut self, link: u32, nets: &[Net]) {
        if let Some(link) = self.links.get_mut(&link) {
            link.nets = nets.to_vec();
        }
    }

    pub fn link_went(&mut self, link: u32, now: Instant) {
        if let Some(link) = self.links.get_mut(&link) {
            link.is_away(now + self.away);
        }
    }

    /// Ask as often as at the beginning.
    pub fn look_again(&mut self, now: Instant) {
        for link in self.links.values_mut() {
            link.pace.restart(now, &mut self.random);
        }
    }

    /// Something arrived from the network `link`. What is broken is left out.
    /// Says whether what is known is another than before; that something was
    /// heard once more is no difference.
    pub fn hear(&mut self, link: u32, from: IpAddr, bytes: &[u8], now: Instant) -> bool {
        let Some(link) = self.links.get_mut(&link) else {
            return false;
        };
        if link.has_sent(bytes, now) {
            return false;
        }
        match Message::read(bytes) {
            Ok(message) if message.is_answer => {
                return link.learn(&self.wanted, from, message, now, &mut self.random);
            }
            Ok(message) => link.overhear(&self.wanted, &message, now),
            Err(why) => tracing::debug!(%from, %why, "a message that cannot be read"),
        }
        false
    }

    /// What to send now, each with its network. It also forgets what is over.
    pub fn due(&mut self, now: Instant) -> Vec<(u32, Vec<u8>)> {
        self.links.retain(|_, link| !link.is_over(now));
        let mut messages = Vec::new();
        for (number, link) in &mut self.links {
            for bytes in link.due(&self.wanted, now, &mut self.random) {
                messages.push((*number, bytes));
            }
        }
        messages
    }

    /// When [`due`](Self::due) has something to do again.
    pub fn wake(&self) -> Option<Instant> {
        self.links.values().map(Link::wake).min()
    }

    /// Every service that is there with all that is needed to reach it.
    pub fn announced(&self) -> Vec<Announced> {
        self.links
            .values()
            .flat_map(|link| link.announced(&self.wanted))
            .collect()
    }

    /// Whether something was left out because there is too much.
    pub fn is_full(&self) -> bool {
        self.links.values().any(|link| link.is_full)
    }
}

#[cfg(test)]
mod tests;
