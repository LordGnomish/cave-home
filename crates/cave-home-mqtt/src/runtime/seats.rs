// SPDX-License-Identifier: Apache-2.0
//! How many network connections there are, altogether and from one address
//! ([`ConnectionLimits`]).
//!
//! A connection counts from the moment it is accepted until its socket has been
//! let go of, whether or not it has said anything. One that is above a limit is
//! still served up to its CONNECT, for two reasons: its client is told why it is
//! turned away, and a device whose connection was lost without the server having
//! noticed takes the place of that one. Only so many are served like that at a
//! time ([`SPARE`]); the next ones are closed at once.

use super::Hub;
use super::log;
use crate::limits::ConnectionLimits;
use crate::v5::reason::ReasonCode;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// How many connections above the limits are heard out at a time: 32. They take
/// until their CONNECT is there, which is a moment, or until the wait for it is
/// over.
const SPARE: usize = 32;

/// For so many addresses it is said that they came without encryption. A home has
/// fewer devices.
const NAMED: usize = 256;

/// The connections there are.
#[derive(Default)]
struct Taken {
    all: usize,
    from: HashMap<IpAddr, usize>,
    /// How many of them are above a limit.
    surplus: usize,
    /// It has been said that there are too many, and there have been more than
    /// half as many ever since.
    is_full: bool,
    /// The same for the connections from one address.
    full: HashSet<IpAddr>,
    /// The addresses of which it has been said that they came without encryption.
    unencrypted: HashSet<IpAddr>,
}

/// Counts the connections of a server.
#[derive(Default)]
pub(super) struct Seats(Mutex<Taken>);

/// The place of one connection. It is free again when this is dropped.
pub(super) struct Seat {
    hub: Arc<Hub>,
    address: IpAddr,
    limits: ConnectionLimits,
    /// Why its client is to be turned away, unless it takes the place of
    /// another connection.
    pub surplus: Option<ReasonCode>,
}

impl Seats {
    fn taken(&self) -> MutexGuard<'_, Taken> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Hub {
    /// Whether it is worth a line in the log that somebody at `address` came
    /// without encryption.
    pub(super) fn is_first_time_unencrypted(&self, address: IpAddr) -> bool {
        let mut taken = self.seats.taken();
        taken.unencrypted.len() < NAMED && taken.unencrypted.insert(address)
    }

    /// A place for a connection from `address`, `None` when it is to be closed at
    /// once.
    pub(super) fn seat(
        self: &Arc<Self>,
        address: IpAddr,
        limits: ConnectionLimits,
    ) -> Option<Seat> {
        // The same device can be known in two ways where a socket takes
        // connections of both versions of IP (RFC 4291 §2.5.5.2).
        let address = address.to_canonical();
        let mut taken = self.seats.taken();
        let from_there = taken.from.get(&address).copied().unwrap_or_default();
        // Waiting is of use where all of them are too many: the next one that
        // leaves makes room (5.0 §3.2.2.2).
        let surplus = if taken.all >= limits.max_connections.max(1) {
            Some(ReasonCode::ServerBusy)
        } else if from_there >= limits.max_per_address.max(1) {
            Some(ReasonCode::QuotaExceeded)
        } else {
            None
        };
        let is_news = match surplus {
            Some(ReasonCode::ServerBusy) => !std::mem::replace(&mut taken.is_full, true),
            Some(_) => taken.full.insert(address),
            None => false,
        };
        let has_place = surplus.is_none() || taken.surplus < SPARE;
        if has_place {
            taken.all += 1;
            *taken.from.entry(address).or_default() += 1;
            taken.surplus += usize::from(surplus.is_some());
        }
        drop(taken);
        if is_news {
            match surplus {
                Some(ReasonCode::ServerBusy) => log::too_many_connections(limits.max_connections),
                _ => log::too_many_from(address, limits.max_per_address),
            }
        }
        has_place.then(|| Seat {
            hub: self.clone(),
            address,
            limits,
            surplus,
        })
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut taken = self.hub.seats.taken();
        taken.all -= 1;
        taken.surplus -= usize::from(self.surplus.is_some());
        let left = taken.from.get(&self.address).map_or(0, |from| from - 1);
        if left == 0 {
            taken.from.remove(&self.address);
        } else {
            taken.from.insert(self.address, left);
        }
        if taken.all <= self.limits.max_connections / 2 {
            taken.is_full = false;
        }
        if left <= self.limits.max_per_address / 2 {
            taken.full.remove(&self.address);
        }
    }
}
