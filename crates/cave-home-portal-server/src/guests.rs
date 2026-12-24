// SPDX-License-Identifier: Apache-2.0
//! Who is connected: how many there are, and how many of each address.

use crate::limits::{CONNECTIONS, CONNECTIONS_OF_ONE_ADDRESS};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The places for connections.
pub struct Room {
    places: Arc<Semaphore>,
    is_full: AtomicBool,
}

impl Room {
    pub fn new() -> Self {
        Self {
            places: Arc::new(Semaphore::new(CONNECTIONS)),
            is_full: AtomicBool::new(false),
        }
    }

    /// A place, which is free again when this is dropped. If there is none,
    /// `has_to_wait` is called and the next one that is free is waited for.
    pub async fn place(&self, has_to_wait: impl FnOnce()) -> Option<OwnedSemaphorePermit> {
        if let Ok(place) = self.places.clone().try_acquire_owned() {
            return Some(place);
        }
        has_to_wait();
        self.is_full.store(true, Ordering::Relaxed);
        let place = self.places.clone().acquire_owned().await;
        self.is_full.store(false, Ordering::Relaxed);
        // There is always one some time, because nobody closes the semaphore.
        place.ok()
    }

    /// Whether whoever comes now has to wait for a place.
    pub fn is_full(&self) -> bool {
        self.is_full.load(Ordering::Relaxed)
    }
}

/// How many connections each address has.
#[derive(Clone, Default)]
pub struct Guests(Arc<Mutex<HashMap<IpAddr, usize>>>);

/// One connection, which counts until this is dropped.
pub struct Guest {
    counted_as: IpAddr,
    guests: Guests,
}

impl Guests {
    /// Count one more connection from `address`, `None` if it has as many as
    /// it can have.
    pub fn welcome(&self, address: IpAddr) -> Option<Guest> {
        let counted_as = counted_as(address);
        let mut guests = self.0.lock();
        let count = guests.entry(counted_as).or_default();
        if *count >= CONNECTIONS_OF_ONE_ADDRESS {
            return None;
        }
        *count += 1;
        drop(guests);
        Some(Guest {
            counted_as,
            guests: self.clone(),
        })
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let mut guests = self.guests.0.lock();
        if let Some(count) = guests.get_mut(&self.counted_as) {
            *count -= 1;
            if *count == 0 {
                guests.remove(&self.counted_as);
            }
        }
    }
}

/// What `address` counts as. An IPv4 address counts as itself, also when an
/// IPv6 socket shows it. With IPv6 a computer gives itself as many addresses
/// as it likes in the network it is in (RFC 4291, section 2.5.1: the last 64
/// bits), so the network counts.
pub const fn counted_as(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V4(address) => IpAddr::V4(address),
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Guests;
    use crate::limits::CONNECTIONS_OF_ONE_ADDRESS;
    use crate::testing::TestResult;
    use std::net::IpAddr;

    /// As many as there can be from `address`.
    fn all_of(guests: &Guests, address: &str) -> Result<Vec<super::Guest>, String> {
        let address: IpAddr = address.parse().map_err(|_| "no address")?;
        let welcome = (0..CONNECTIONS_OF_ONE_ADDRESS).map(|number| {
            let guest = guests.welcome(address);
            guest.ok_or_else(|| format!("number {number} was not let in"))
        });
        welcome.collect()
    }

    #[test]
    fn an_address_has_its_share_and_not_one_more() -> TestResult {
        let guests = Guests::default();
        let mut there = all_of(&guests, "192.0.2.7")?;
        assert!(guests.welcome("192.0.2.7".parse()?).is_none());
        // It is the same one behind an IPv6 socket.
        assert!(guests.welcome("::ffff:192.0.2.7".parse()?).is_none());
        assert!(guests.welcome("192.0.2.8".parse()?).is_some());

        there.pop();
        assert!(guests.welcome("192.0.2.7".parse()?).is_some());
        drop(there);
        assert!(guests.0.lock().is_empty(), "nobody is there any more");
        Ok(())
    }

    #[test]
    fn with_ipv6_a_network_counts_as_one() -> TestResult {
        let guests = Guests::default();
        let _there = all_of(&guests, "2001:db8:1:2:3:4:5:6")?;
        assert!(guests.welcome("2001:db8:1:2::9".parse()?).is_none());
        assert!(guests.welcome("2001:db8:1:3::9".parse()?).is_some());
        Ok(())
    }
}
