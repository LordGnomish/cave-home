// SPDX-License-Identifier: Apache-2.0
//! How much of something each address has, of all there is of it: of the
//! connections, the watches, and the bytes that are on their way. The page of
//! the home counts its connections in the same way (cave-home-portal-server,
//! `src/guests.rs`).

use super::limits::{CONNECTIONS, CONNECTIONS_OF_ONE_ADDRESS};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Whoever has something, by address.
#[derive(Clone)]
pub struct Guests {
    /// How much there is.
    all: usize,
    /// How much of it an address can have.
    most: usize,
    counts: Arc<Mutex<Counts>>,
}

/// What is taken.
#[derive(Default)]
struct Counts {
    all: usize,
    of: HashMap<IpAddr, usize>,
}

/// What somebody has until this is dropped.
pub struct Guest {
    amount: usize,
    counted_as: IpAddr,
    guests: Guests,
}

impl Guests {
    /// The connections to the port at `address`. Nobody is there yet.
    pub fn at(address: IpAddr) -> Self {
        Self::share(CONNECTIONS, CONNECTIONS_OF_ONE_ADDRESS, address)
    }

    /// Everybody who shares `all` of something at the port at `address`: one of
    /// them can have half.
    pub fn of(all: usize, address: IpAddr) -> Self {
        Self::share(all, all / 2, address)
    }

    /// If only this computer gets to the port at `address`, everybody comes from
    /// it and there is nobody to share with. Otherwise an address can have `most`
    /// of `all`.
    fn share(all: usize, most: usize, address: IpAddr) -> Self {
        let is_alone = address.to_canonical().is_loopback();
        Self {
            all,
            most: if is_alone { all } else { most },
            counts: Arc::default(),
        }
    }

    /// Count one more for `address`, `None` if it has as many as it can have.
    pub fn welcome(&self, address: IpAddr) -> Option<Guest> {
        self.take(address, 1)
    }

    /// Count `amount` more for `address`, `None` if there is not so much left
    /// for it. Whoever wants more than an address can have gets it when it has
    /// nothing else.
    pub fn take(&self, address: IpAddr, amount: usize) -> Option<Guest> {
        let amount = amount.min(self.most);
        let counts = self.counts();
        if !self.is_room(&counts, address, amount) {
            return None;
        }
        Some(self.count(counts, address, amount))
    }

    /// How much an address can have.
    pub const fn most(&self) -> usize {
        self.most
    }

    /// Whether [`Self::take`] would get `amount` for `address` now.
    pub fn have(&self, address: IpAddr, amount: usize) -> bool {
        self.is_room(&self.counts(), address, amount.min(self.most))
    }

    fn is_room(&self, counts: &Counts, address: IpAddr, amount: usize) -> bool {
        counts.of(address) + amount <= self.most && counts.all + amount <= self.all
    }

    /// Count `amount` more for `address`, whether there is so much or not: it is
    /// there already.
    pub fn take_anyway(&self, address: IpAddr, amount: usize) -> Guest {
        self.count(self.counts(), address, amount)
    }

    /// Whether nothing is left for `address`.
    pub fn have_no_more_for(&self, address: IpAddr) -> bool {
        let counts = self.counts();
        counts.all >= self.all || counts.of(address) >= self.most
    }

    fn count(&self, mut counts: MutexGuard<'_, Counts>, address: IpAddr, amount: usize) -> Guest {
        let counted_as = counted_as(address);
        counts.all += amount;
        *counts.of.entry(counted_as).or_default() += amount;
        drop(counts);
        Guest {
            amount,
            counted_as,
            guests: self.clone(),
        }
    }

    fn counts(&self) -> MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Counts {
    fn of(&self, address: IpAddr) -> usize {
        self.of.get(&counted_as(address)).copied().unwrap_or(0)
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.all == 0 && self.of.is_empty()
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let mut counts = self.guests.counts();
        counts.all -= self.amount;
        if let Some(count) = counts.of.get_mut(&self.counted_as) {
            *count -= self.amount;
            if *count == 0 {
                counts.of.remove(&self.counted_as);
            }
        }
    }
}

/// What `address` counts as. An IPv4 address counts as itself, also when an
/// IPv6 socket shows it. With IPv6 a computer gives itself as many addresses
/// as it likes in the network it is in (RFC 4291, section 2.5.1: the last 64
/// bits), so the network counts.
const fn counted_as(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) if !address.is_loopback() => {
            let [a, b, c, d, ..] = address.segments();
            IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
        address => address,
    }
}

#[cfg(test)]
mod tests {
    use super::{Guest, Guests};
    use crate::own_port::limits::{CONNECTIONS, CONNECTIONS_OF_ONE_ADDRESS};
    use std::net::IpAddr;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// As many as `address` can have, and not one more.
    fn all_of(guests: &Guests, address: &str) -> Result<Vec<Guest>, std::net::AddrParseError> {
        let address: IpAddr = address.parse()?;
        let mut there = Vec::new();
        while let Some(guest) = guests.welcome(address) {
            there.push(guest);
        }
        Ok(there)
    }

    #[test]
    fn an_address_has_half_of_all_and_not_one_more() -> TestResult {
        for port in ["0.0.0.0", "::", "192.0.2.1"] {
            let guests = Guests::at(port.parse()?);
            let mut there = all_of(&guests, "192.0.2.7")?;
            assert_eq!(there.len(), CONNECTIONS_OF_ONE_ADDRESS);
            // It is the same one behind an IPv6 socket.
            assert!(guests.welcome("::ffff:192.0.2.7".parse()?).is_none());
            // The other half is for others, and for this computer.
            for other in ["192.0.2.8", "127.0.0.1", "::1"] {
                assert!(guests.welcome(other.parse()?).is_some(), "{other}");
            }
            there.pop();
            assert!(guests.welcome("192.0.2.7".parse()?).is_some());
            drop(there);
            assert!(guests.counts().is_empty(), "nobody is there any more");
        }
        Ok(())
    }

    #[test]
    fn with_ipv6_a_network_counts_as_one() -> TestResult {
        let guests = Guests::at("::".parse()?);
        let there = all_of(&guests, "2001:db8:1:2:3:4:5:6")?;
        assert_eq!(there.len(), CONNECTIONS_OF_ONE_ADDRESS);
        assert!(guests.welcome("2001:db8:1:2::9".parse()?).is_none());
        assert!(guests.welcome("2001:db8:1:3::9".parse()?).is_some());
        Ok(())
    }

    #[test]
    fn where_only_this_computer_comes_it_has_all_there_are() -> TestResult {
        for port in ["127.0.0.1", "127.0.0.2", "::1", "::ffff:127.0.0.1"] {
            let there = all_of(&Guests::at(port.parse()?), "127.0.0.1")?;
            assert_eq!(there.len(), CONNECTIONS, "{port}");
        }
        Ok(())
    }

    /// All of it has an end, however many share it.
    #[test]
    fn there_is_no_more_than_all_of_it() -> TestResult {
        let bytes = Guests::of(100, "0.0.0.0".parse()?);
        let first = bytes.take("192.0.2.1".parse()?, 40).ok_or("no room")?;
        assert!(bytes.take("192.0.2.1".parse()?, 11).is_none());
        assert!(!bytes.have_no_more_for("192.0.2.1".parse()?));
        assert!(!bytes.have("192.0.2.1".parse()?, 11));
        assert!(bytes.have("192.0.2.1".parse()?, 10));
        let second = bytes.take("192.0.2.2".parse()?, 50).ok_or("no room")?;
        assert!(bytes.have_no_more_for("192.0.2.2".parse()?));
        assert!(bytes.take("192.0.2.3".parse()?, 11).is_none());
        let third = bytes.take("192.0.2.3".parse()?, 10).ok_or("no room")?;
        assert!(bytes.have_no_more_for("192.0.2.3".parse()?));
        // What is there already is counted, too.
        let fourth = bytes.take_anyway("192.0.2.3".parse()?, 1000);
        drop((first, second, third));
        assert!(bytes.have_no_more_for("192.0.2.1".parse()?));
        drop(fourth);
        assert!(bytes.counts().is_empty());
        Ok(())
    }

    #[test]
    fn something_larger_than_all_finds_room_alone() -> TestResult {
        let bytes = Guests::of(100, "0.0.0.0".parse()?);
        let small = bytes.take("192.0.2.1".parse()?, 1).ok_or("no room")?;
        assert!(bytes.take("192.0.2.1".parse()?, 1000).is_none());
        drop(small);
        let large = bytes.take("192.0.2.1".parse()?, 1000).ok_or("no room")?;
        assert!(bytes.take("192.0.2.1".parse()?, 1).is_none());
        drop(large);
        assert!(bytes.counts().is_empty());
        Ok(())
    }
}
