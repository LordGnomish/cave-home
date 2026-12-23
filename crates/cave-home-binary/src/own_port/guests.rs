// SPDX-License-Identifier: Apache-2.0
//! How many connections each address has. The page of the home counts in the
//! same way (cave-home-portal-server, `src/guests.rs`).

use super::limits::{CONNECTIONS, CONNECTIONS_OF_ONE_ADDRESS};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Whoever is connected, by address.
#[derive(Clone)]
pub struct Guests {
    /// The most connections an address can have.
    most: usize,
    counts: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

/// One connection, which counts until this is dropped.
pub struct Guest {
    counted_as: IpAddr,
    guests: Guests,
}

impl Guests {
    /// Nobody is there yet. The port is at `address`: if only this computer
    /// gets there, everybody comes from it and there is nobody to share with.
    pub fn at(address: IpAddr) -> Self {
        let most = if address.to_canonical().is_loopback() {
            CONNECTIONS
        } else {
            CONNECTIONS_OF_ONE_ADDRESS
        };
        Self {
            most,
            counts: Arc::default(),
        }
    }

    /// Count one more connection from `address`, `None` if it has as many as
    /// it can have.
    pub fn welcome(&self, address: IpAddr) -> Option<Guest> {
        let counted_as = counted_as(address);
        let mut counts = self.counts();
        let count = counts.entry(counted_as).or_default();
        if *count >= self.most {
            return None;
        }
        *count += 1;
        drop(counts);
        Some(Guest {
            counted_as,
            guests: self.clone(),
        })
    }

    fn counts(&self) -> MutexGuard<'_, HashMap<IpAddr, usize>> {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let mut counts = self.guests.counts();
        if let Some(count) = counts.get_mut(&self.counted_as) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.counted_as);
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
}
