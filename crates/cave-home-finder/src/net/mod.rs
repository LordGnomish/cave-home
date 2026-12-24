// SPDX-License-Identifier: Apache-2.0
//! The networks this computer is in, and the sockets there.

mod links;
mod sockets;

pub use links::{Interfaces, Link, NAMES, links, names_in};
pub use sockets::{Heard, Sockets, Way};

use std::net::IpAddr;

/// An address of this computer, with the size of the network it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Net {
    pub address: IpAddr,
    /// How many bits in front are the same for everybody in the network.
    pub prefix: u8,
}

impl Net {
    pub const fn new(address: IpAddr, prefix: u8) -> Self {
        Self { address, prefix }
    }

    /// Whether `other` is in this network, without a router between them.
    pub fn has(&self, other: IpAddr) -> bool {
        match (self.address, other) {
            (IpAddr::V4(own), IpAddr::V4(other)) => {
                let shift = 32_u32.saturating_sub(self.prefix.into());
                (own.to_bits() ^ other.to_bits())
                    .checked_shr(shift)
                    .is_none_or(|different| different == 0)
            }
            (IpAddr::V6(own), IpAddr::V6(other)) => {
                let shift = 128_u32.saturating_sub(self.prefix.into());
                (own.to_bits() ^ other.to_bits())
                    .checked_shr(shift)
                    .is_none_or(|different| different == 0)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::at;

    #[test]
    fn who_is_in_the_network_of_the_hub() {
        for (own, prefix, other, is_in) in [
            ("192.0.2.1", 24, "192.0.2.200", true),
            ("192.0.2.1", 24, "192.0.3.1", false),
            ("192.0.2.1", 32, "192.0.2.2", false),
            ("192.0.2.1", 0, "198.51.100.1", true),
            ("2001:db8::1", 64, "2001:db8::ffff:1", true),
            ("2001:db8::1", 64, "2001:db8:0:1::1", false),
            ("192.0.2.1", 0, "2001:db8::1", false),
        ] {
            let net = Net::new(at(own), prefix);
            assert_eq!(net.has(at(other)), is_in, "{own}/{prefix} {other}");
        }
    }
}
