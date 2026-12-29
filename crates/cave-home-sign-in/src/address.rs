// SPDX-License-Identifier: Apache-2.0
//! Whose an address is.

use std::net::{IpAddr, Ipv6Addr};

/// What `address` counts as where connections or wrong passwords are counted by
/// address: at the page, at the port of the devices, and at the home's own.
///
/// An IPv4 address counts as itself, also when an IPv6 socket shows it. With IPv6 a
/// computer gives itself as many addresses as it likes in the network it is in (RFC
/// 4291, section 2.5.1: the last 64 bits), so the network counts. This computer itself
/// (`::1`) belongs to none.
#[must_use]
pub const fn counted_as(address: IpAddr) -> IpAddr {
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
    use super::counted_as;
    use std::net::{AddrParseError, IpAddr};

    #[test]
    fn an_address_counts_as_itself_and_with_ipv6_as_its_network() -> Result<(), AddrParseError> {
        for (address, expected) in [
            ("192.0.2.7", "192.0.2.7"),
            ("::ffff:192.0.2.7", "192.0.2.7"),
            ("2001:db8:1:2:3:4:5:6", "2001:db8:1:2::"),
            ("fe80::1", "fe80::"),
            ("::1", "::1"),
        ] {
            let address: IpAddr = address.parse()?;
            assert_eq!(counted_as(address), expected.parse::<IpAddr>()?);
        }
        Ok(())
    }
}
