// SPDX-License-Identifier: Apache-2.0
//! How many network connections there are, altogether and from one address
//! ([`ConnectionLimits`]).
//!
//! A connection counts from the moment it is accepted until its socket has been
//! let go of, whether or not it has said anything. One that is above a limit is
//! still served up to its CONNECT, for two reasons: its client is told why it is
//! turned away, and a device whose connection was lost without the server having
//! noticed takes the place of that one. Only so many are served like that at a
//! time ([`SPARE`]); the next ones are closed at once. A device that has taken
//! its place back is not one of these any more, so that a whole home can come
//! back. The connection it had before is closed, which takes a while when nobody
//! reads from it, so there are never more than twice as many as the limit, and
//! those that are heard out.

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

/// For so many addresses it is said that they came without encryption, or did not
/// agree on one. A home has fewer devices.
const NAMED: usize = 256;

/// The connections there are.
#[derive(Default)]
struct Taken {
    all: usize,
    from: HashMap<IpAddr, usize>,
    /// The numbers of those that are above a limit.
    surplus: HashSet<u64>,
    /// The number of the next one.
    next: u64,
    /// It has been said that there are too many, and there have been more than
    /// half as many ever since.
    is_full: bool,
    /// The same for the connections from one address.
    full: HashSet<IpAddr>,
    /// The addresses of which it has been said that they came without encryption.
    unencrypted: HashSet<IpAddr>,
    /// Those of which it has been said that no encryption was agreed on.
    disagreed: HashSet<IpAddr>,
}

/// Counts the connections of a server.
#[derive(Default)]
pub(super) struct Seats(Mutex<Taken>);

/// The place of one connection. It is free again when this is dropped.
pub(super) struct Seat {
    hub: Arc<Hub>,
    address: IpAddr,
    limits: ConnectionLimits,
    number: u64,
    /// Set for one that is above a limit.
    pub surplus: Option<Surplus>,
}

/// One that is above a limit.
#[derive(Clone, Copy)]
pub(super) struct Surplus {
    number: u64,
    /// Why its client is to be turned away, unless it takes the place of
    /// another connection.
    pub reason: ReasonCode,
}

impl Surplus {
    /// The same connection, whose client is told `reason`.
    pub(super) const fn for_reason(self, reason: ReasonCode) -> Self {
        Self { reason, ..self }
    }
}

impl Seats {
    fn taken(&self) -> MutexGuard<'_, Taken> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The connection `surplus` has taken the place of another one, and is not
    /// above a limit any more once that one has been closed.
    pub(super) fn has_its_place(&self, surplus: Surplus) {
        self.taken().surplus.remove(&surplus.number);
    }
}

impl Hub {
    /// Whether it is worth a line in the log that somebody at `address` came
    /// without encryption.
    pub(super) fn is_first_time_unencrypted(&self, address: IpAddr) -> bool {
        let mut taken = self.seats.taken();
        taken.unencrypted.len() < NAMED && taken.unencrypted.insert(address)
    }

    /// The same for somebody with whom there was no encryption to agree on.
    pub(super) fn is_first_time_disagreed(&self, address: IpAddr) -> bool {
        let mut taken = self.seats.taken();
        taken.disagreed.len() < NAMED && taken.disagreed.insert(address)
    }

    /// Somebody at `address` came encrypted. If that ends one day, it is worth a line
    /// again.
    pub(super) fn has_agreed(&self, address: IpAddr) {
        self.seats.taken().disagreed.remove(&address);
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
        let (altogether, per_address) =
            (limits.max_connections.max(1), limits.max_per_address.max(1));
        let reason = if taken.all >= altogether {
            Some(ReasonCode::ServerBusy)
        } else if from_there >= per_address {
            Some(ReasonCode::QuotaExceeded)
        } else {
            None
        };
        let is_news = match reason {
            Some(ReasonCode::ServerBusy) => !std::mem::replace(&mut taken.is_full, true),
            Some(_) => taken.full.insert(address),
            None => false,
        };
        // The connections that others have taken the place of are among them.
        let most = |limit: usize| limit.saturating_mul(2).saturating_add(SPARE);
        let has_place = reason.is_none()
            || taken.surplus.len() < SPARE
                && taken.all < most(altogether)
                && from_there < most(per_address);
        let number = taken.next;
        if has_place {
            taken.next += 1;
            taken.all += 1;
            *taken.from.entry(address).or_default() += 1;
            if reason.is_some() {
                taken.surplus.insert(number);
            }
        }
        drop(taken);
        if is_news {
            match reason {
                Some(ReasonCode::ServerBusy) => log::too_many_connections(limits.max_connections),
                _ => log::too_many_from(address, limits.max_per_address),
            }
        }
        has_place.then(|| Seat {
            hub: self.clone(),
            address,
            limits,
            number,
            surplus: reason.map(|reason| Surplus { number, reason }),
        })
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut taken = self.hub.seats.taken();
        taken.all -= 1;
        taken.surplus.remove(&self.number);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::auth::Authenticator;
    use crate::broker::{Broker, BrokerConfig};
    use std::net::AddrParseError;

    /// A device can have many addresses there, and they count as one.
    #[test]
    fn an_ipv6_network_counts_as_one_address() -> Result<(), AddrParseError> {
        let auth = Authenticator::default();
        let hub = Hub::new(Broker::new(BrokerConfig::default(), auth));
        let limits = ConnectionLimits {
            max_per_address: 2,
            ..ConnectionLimits::DEFAULT
        };
        let mut seats = Vec::new();
        for (address, is_one_more) in [
            ("2001:db8::1", false),
            ("2001:db8::2", false),
            ("2001:db8::3", true),
            ("2001:db8:0:1::3", false),
            ("192.0.2.1", false),
            ("::ffff:192.0.2.1", false),
            ("192.0.2.1", true),
            ("192.0.2.2", false),
        ] {
            let seat = hub.seat(address.parse()?, limits);
            let surplus = seat.as_ref().map(|seat| seat.surplus.is_some());
            assert_eq!(surplus, Some(is_one_more), "{address}");
            seats.push(seat);
        }
        drop(seats);
        assert!(hub.seats.taken().from.is_empty());
        Ok(())
    }
}
