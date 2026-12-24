// SPDX-License-Identifier: Apache-2.0
//! Addresses that belong together.

use crate::name::NoName;
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

/// The addresses with the same beginning, or a single one: `192.0.2.0/24`,
/// `2001:db8::/32`, `192.0.2.7`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Network {
    pub(crate) address: IpAddr,
    /// So many bits of it are the same.
    pub(crate) length: u8,
}

impl Network {
    pub(crate) const fn new(address: IpAddr, length: u8) -> Self {
        Self { address, length }
    }

    /// Whether it is a single address.
    #[must_use]
    pub const fn is_single(&self) -> bool {
        self.length == if self.address.is_ipv4() { 32 } else { 128 }
    }

    /// Whether `address` is one of them. An IPv4 address is the same one when an
    /// IPv6 socket shows it.
    #[must_use]
    pub fn has(&self, address: IpAddr) -> bool {
        match (address.to_canonical(), self.address) {
            (IpAddr::V4(address), IpAddr::V4(network)) => {
                let others = u32::MAX.checked_shr(self.length.into()).unwrap_or(0);
                address.to_bits() | others == network.to_bits() | others
            }
            (IpAddr::V6(address), IpAddr::V6(network)) => {
                let others = u128::MAX.checked_shr(self.length.into()).unwrap_or(0);
                address.to_bits() | others == network.to_bits() | others
            }
            _ => false,
        }
    }
}

impl FromStr for Network {
    type Err = NoName;

    fn from_str(text: &str) -> Result<Self, NoName> {
        let (address, length) = text
            .split_once('/')
            .map_or((text, None), |(address, length)| (address, Some(length)));
        let address: IpAddr = address.trim().parse().map_err(|_| NoName)?;
        let longest = if address.is_ipv4() { 32 } else { 128 };
        let length = length.map_or(Ok(longest), str::parse).map_err(|_| NoName)?;
        let network = Self::new(address, length);
        (length <= longest).then_some(network).ok_or(NoName)
    }
}

impl fmt::Display for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.address, self.length)
    }
}

#[cfg(test)]
mod tests {
    use super::Network;

    #[test]
    fn a_network_has_the_addresses_with_its_beginning() -> Result<(), Box<dyn std::error::Error>> {
        for (network, address, expected) in [
            ("192.0.2.0/24", "192.0.2.255", true),
            ("192.0.2.0/24", "192.0.3.0", false),
            // Whoever writes their own address with a length means the network.
            ("192.0.2.7/24", "192.0.2.9", true),
            ("192.0.2.7", "192.0.2.7", true),
            ("192.0.2.7", "192.0.2.6", false),
            ("192.0.2.7", "::ffff:192.0.2.7", true),
            ("0.0.0.0/0", "203.0.113.9", true),
            ("0.0.0.0/0", "2001:db8::1", false),
            ("2001:db8::/32", "2001:db8:ffff::1", true),
            ("2001:db8::/32", "2001:db9::1", false),
            ("::/0", "2001:db8::1", true),
            ("::1", "::1", true),
        ] {
            let read: Network = network.parse()?;
            assert_eq!(read.has(address.parse()?), expected, "{network} {address}");
            let is_single = matches!(network, "192.0.2.7" | "::1");
            assert_eq!(read.is_single(), is_single, "{network}");
        }
        for text in [
            "",
            "192.0.2.0/33",
            "192.0.2/24",
            "hub",
            "::/129",
            "::1/x",
            "1.2.3.4/-1",
        ] {
            assert!(text.parse::<Network>().is_err(), "{text}");
        }
        Ok(())
    }
}
