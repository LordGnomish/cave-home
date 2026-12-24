// SPDX-License-Identifier: Apache-2.0
//! What the authority of a home may speak for (RFC 5280, section 4.2.1.10).
//!
//! A phone that trusts an authority trusts it for every page in the world. This one
//! says about itself that it is for names and addresses inside a home only, and a
//! system that reads that takes nothing else from it, whoever may have got hold of
//! its key.
//!
//! The standard wants this part to be marked as critical: whoever does not know it
//! must refuse the certificate. That is not done here, because small devices do not
//! know it. Everybody who does know it goes by it either way.

use crate::name::Name;
use crate::network::Network;
use crate::pair::address_in;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use x509_parser::extensions::{GeneralName, NameConstraints};
use x509_parser::prelude::X509Certificate;

/// The number of this part of a certificate, `id-ce-nameConstraints`.
pub const OID: [u64; 4] = [2, 5, 29, 30];

/// Endings that nobody can have in the internet, and the one that the routers of one
/// maker give to a home: RFC 6761, RFC 6762, RFC 8375, and what ICANN keeps free.
const ENDINGS: [&str; 8] = [
    "localhost",
    "local",
    "home.arpa",
    "internal",
    "lan",
    "home",
    "localdomain",
    "fritz.box",
];

/// The networks that are inside a home: RFC 1918, RFC 6598, RFC 3927, RFC 4193, RFC
/// 4291, and the computer itself.
const NETWORKS: [Network; 9] = [
    Network::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 0)), 8),
    Network::new(IpAddr::V4(Ipv4Addr::new(172, 16, 0, 0)), 12),
    Network::new(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 0)), 16),
    Network::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 0)), 10),
    Network::new(IpAddr::V4(Ipv4Addr::new(169, 254, 0, 0)), 16),
    Network::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 0)), 8),
    Network::new(IpAddr::V6(Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0)), 7),
    Network::new(IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0)), 10),
    Network::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 128),
];

/// The names and networks that are permitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constraints {
    /// With everything below them.
    names: Vec<String>,
    networks: Vec<Network>,
}

/// Whether `name` is `ending` or stands below it.
fn is_below(name: &str, ending: &str) -> bool {
    let above = name.strip_suffix(ending);
    above.is_some_and(|above| above.is_empty() || above.ends_with('.'))
}

/// Whether nobody in the internet can have `name`: one of a single word, or one with
/// an ending that is for homes.
pub fn is_only_in_a_home(name: &str) -> bool {
    !name.contains('.') || ENDINGS.iter().any(|ending| is_below(name, ending))
}

impl Constraints {
    /// Those for a home that is called `names` when its authority is made. The
    /// addresses of a home are not always among those that are for homes.
    pub fn of_a_home(names: &[Name]) -> Self {
        let mut constraints = Self {
            names: ENDINGS.map(str::to_owned).to_vec(),
            networks: NETWORKS.to_vec(),
        };
        for name in names {
            if constraints.permit(name) {
                continue;
            }
            match name {
                Name::Word(name) => constraints.names.push(name.clone()),
                Name::Address(address) => {
                    let whole = if address.is_ipv4() { 32 } else { 128 };
                    constraints.networks.push(Network::new(*address, whole));
                }
            }
        }
        constraints
    }

    /// Those that stand in `certificate`, `None` if it has none.
    pub fn in_certificate(certificate: &X509Certificate<'_>) -> Option<Self> {
        let found = certificate.name_constraints().ok().flatten()?;
        let NameConstraints {
            permitted_subtrees: Some(permitted),
            ..
        } = found.value
        else {
            return None;
        };
        let mut constraints = Self {
            names: Vec::new(),
            networks: Vec::new(),
        };
        for subtree in permitted {
            match &subtree.base {
                GeneralName::DNSName(name) => constraints.names.push((*name).to_owned()),
                GeneralName::IPAddress(bytes) => {
                    let (address, mask) = bytes.split_at(bytes.len() / 2);
                    let length: u32 = mask.iter().map(|byte| byte.count_ones()).sum();
                    let network = address_in(address).zip(u8::try_from(length).ok());
                    let network = network.map(|(address, length)| Network::new(address, length));
                    constraints.networks.extend(network);
                }
                _ => {}
            }
        }
        Some(constraints)
    }

    /// Whether a certificate for `name` counts.
    pub fn permit(&self, name: &Name) -> bool {
        match name {
            Name::Word(name) => self.names.iter().any(|ending| is_below(name, ending)),
            Name::Address(address) => {
                let mut networks = self.networks.iter();
                networks.any(|network| network.has(*address))
            }
        }
    }

    /// The content of this part of a certificate, in DER.
    pub fn to_der(&self) -> Vec<u8> {
        const SEQUENCE: u8 = 0x30;
        const PERMITTED: u8 = 0xa0;
        const DNS_NAME: u8 = 0x82;
        const ADDRESS: u8 = 0x87;
        let names = self.names.iter();
        let names = names.map(|name| tagged(DNS_NAME, name.as_bytes()));
        let networks = self.networks.iter().map(|network| {
            let (mut bytes, count) = match network.address {
                IpAddr::V4(address) => (address.octets().to_vec(), 4),
                IpAddr::V6(address) => (address.octets().to_vec(), 16),
            };
            let length = u32::from(network.length);
            bytes.extend((0..count).map(|index: u32| {
                let ones = length.saturating_sub(index * 8).min(8);
                u8::try_from(0xff00_u32 >> ones & 0xff).unwrap_or_default()
            }));
            tagged(ADDRESS, &bytes)
        });
        let subtrees: Vec<u8> = names
            .chain(networks)
            .flat_map(|name| tagged(SEQUENCE, &name))
            .collect();
        tagged(SEQUENCE, &tagged(PERMITTED, &subtrees))
    }
}

/// `content` with its kind and its length in front (X.690, section 8.1).
fn tagged(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut whole = vec![tag];
    if content.len() < 0x80 {
        whole.extend(u8::try_from(content.len()));
    } else {
        let length = content.len().to_be_bytes();
        let length: Vec<u8> = length.into_iter().skip_while(|byte| *byte == 0).collect();
        whole.extend(u8::try_from(length.len()).map(|count| 0x80 | count));
        whole.extend(length);
    }
    whole.extend_from_slice(content);
    whole
}
