// SPDX-License-Identifier: Apache-2.0
//! Searching for `UniFi` devices.
//!
//! Ubiquiti has not published how its devices find each other. The messages
//! are those of `unifi-discovery` (Apache-2.0), which Home Assistant uses, in the
//! version that `parity.manifest.toml` names: a head with version, command and
//! length, then fields with a type, a length and a value.

use crate::sighting::mac_of;
use crate::text::{clean, hex_of};
use std::net::{Ipv4Addr, SocketAddrV4};

/// The most addresses of one device, as over mDNS.
const MOST_ADDRESSES: usize = 16;

/// Where the devices listen, besides at the address for everybody.
pub const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(233, 89, 188, 1), 10001);

/// The questions in both versions: devices answer one or the other.
pub const SEARCH: [[u8; 4]; 2] = [[1, 0, 0, 0], [2, 8, 0, 0]];

/// What a device has answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub mac: Option<String>,
    pub name: Option<String>,
    /// The short name of the model, as in `UVC G4 Doorbell` or `UDMPRO`.
    pub platform: Option<String>,
    /// The long one, from newer devices.
    pub model: Option<String>,
    /// Its own ones, in every network it is in.
    pub addresses: Vec<Ipv4Addr>,
    /// Only the consoles answer in this version.
    pub is_console: bool,
}

/// The answer in `bytes`; none if it is something else, a question of somebody
/// for example.
pub fn read(bytes: &[u8]) -> Option<Reply> {
    let ([version, command, high, low], rest) = bytes.split_first_chunk::<4>()?;
    let length = usize::from(u16::from_be_bytes([*high, *low]));
    let is_console = match (version, command) {
        (1, 0) => false,
        (0, _) | (2, 6 | 9) => true,
        _ => return None,
    };
    if length == 0 {
        return None;
    }
    let mut fields = rest.get(..length)?;
    let mut reply = Reply {
        is_console,
        ..Reply::default()
    };
    let mut for_people = None;
    let mut announced: Vec<([u8; 6], [u8; 4])> = Vec::new();
    while let Some(([kind, high, low], behind)) = fields.split_first_chunk::<3>() {
        let length = usize::from(u16::from_be_bytes([*high, *low]));
        // One that is cut off ends the reading; the ones before it count.
        let Some((value, behind)) = behind.split_at_checked(length) else {
            break;
        };
        fields = behind;
        let text = || clean(&String::from_utf8_lossy(value));
        match kind {
            0x01 => reply.mac = mac_of(&hex_of(value)),
            // An address of six bytes, then one of IP; the second kind is the
            // one it wants to be reached at.
            0x02 | 0x2f => {
                if let Some((mac, rest)) = value.split_first_chunk::<6>() {
                    announced.extend(rest.first_chunk::<4>().map(|ip| (*mac, *ip)));
                }
            }
            0x06 => for_people = text(),
            0x0b => reply.name = text(),
            0x0c => reply.platform = text(),
            0x14 if reply.model.is_none() => reply.model = text(),
            0x15 => reply.model = text(),
            _ => {}
        }
    }
    // The name for people has spaces where the other one has lines.
    reply.name = for_people.or(reply.name);
    if reply.mac.is_none() {
        let mut macs = announced.iter().map(|(mac, _)| hex_of(mac));
        reply.mac = macs.find_map(|mac| mac_of(&mac));
    }
    // A console names its neighbours and its provider as well. Its own hardware
    // addresses differ in the last byte only.
    let own = reply.mac.as_deref().and_then(|mac| mac.get(..10));
    for (mac, ip) in announced {
        if reply.addresses.len() == MOST_ADDRESSES {
            break;
        }
        let ip = Ipv4Addr::from(ip);
        let is_own = own.is_some() && hex_of(&mac).get(..10) == own;
        if is_own && !ip.is_unspecified() && !reply.addresses.contains(&ip) {
            reply.addresses.push(ip);
        }
    }
    Some(reply)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// What a device answers in this version, with these fields.
    pub fn answer(head: [u8; 2], fields: &[(u8, &[u8])]) -> Vec<u8> {
        let mut rest = Vec::new();
        for (kind, value) in fields {
            rest.push(*kind);
            rest.extend(u16::try_from(value.len()).unwrap_or(0).to_be_bytes());
            rest.extend(*value);
        }
        let length = u16::try_from(rest.len()).unwrap_or(0).to_be_bytes();
        [&head[..], &length, &rest].concat()
    }

    const MAC: [u8; 6] = [2, 0, 0x5e, 0xaa, 0, 0x40];

    #[test]
    fn a_doorbell_answers() {
        let bytes = answer(
            [1, 0],
            &[
                (0x02, &[&MAC[..], &[192, 0, 2, 9]].concat()),
                (0x01, &MAC),
                (0x0a, &[0, 0, 0, 1]),
                (0x0b, b"Front door"),
                (0x0c, b"UVC G4 Doorbell"),
            ],
        );
        assert_eq!(
            read(&bytes),
            Some(Reply {
                mac: Some("02005eaa0040".to_owned()),
                name: Some("Front door".to_owned()),
                platform: Some("UVC G4 Doorbell".to_owned()),
                model: None,
                addresses: vec![Ipv4Addr::new(192, 0, 2, 9)],
                is_console: false,
            })
        );
    }

    #[test]
    fn a_console_answers_in_another_version() {
        for head in [[2, 6], [2, 9], [0, 0]] {
            let bytes = answer(head, &[(0x01, &MAC), (0x15, b"Dream Machine")]);
            let reply = read(&bytes).unwrap_or_default();
            assert!(reply.is_console);
            assert_eq!(reply.model.as_deref(), Some("Dream Machine"));
        }
    }

    #[test]
    fn a_console_has_a_name_for_people_and_an_address_in_each_network() {
        let at = |last: u8, ip: [u8; 4]| [&[2, 0, 0x5e, 0xaa, 0, last][..], &ip].concat();
        let bytes = answer(
            [2, 9],
            &[
                (0x0b, b"Living-Room"),
                (0x02, &at(0x41, [192, 0, 2, 1])),
                (0x02, &at(0x42, [198, 51, 100, 1])),
                // The provider, a neighbour, and an address nobody has set.
                (0x02, &[2, 0, 0x5e, 0xbb, 0, 0x41, 203, 0, 113, 1]),
                (0x02, &at(0x43, [0, 0, 0, 0])),
                (0x2f, &at(0x41, [192, 0, 2, 1])),
                (0x06, b"Living Room"),
                (0x01, &MAC),
            ],
        );
        let reply = read(&bytes).unwrap_or_default();
        assert_eq!(reply.name.as_deref(), Some("Living Room"));
        let expected = [[192, 0, 2, 1], [198, 51, 100, 1]].map(Ipv4Addr::from);
        assert_eq!(reply.addresses, expected);
    }

    #[test]
    fn a_console_has_a_limit_for_its_addresses() {
        let own: Vec<Vec<u8>> = (1..=200_u8)
            .map(|last| [&MAC[..], &[192, 0, 2, last]].concat())
            .collect();
        let fields: Vec<(u8, &[u8])> = own.iter().map(|one| (0x02, one.as_slice())).collect();
        let reply = read(&answer([2, 9], &fields)).unwrap_or_default();
        assert_eq!(reply.mac.as_deref(), Some("02005eaa0040"));
        assert_eq!(reply.addresses.len(), 16);
        assert_eq!(reply.addresses[0], Ipv4Addr::new(192, 0, 2, 1));
    }

    #[test]
    fn a_question_is_no_answer() {
        for question in SEARCH {
            assert_eq!(read(&question), None);
        }
        assert_eq!(read(&answer([2, 8], &[(1, &MAC)])), None);
    }

    #[test]
    fn what_is_cut_off_or_broken_is_left_out() {
        let bytes = answer([1, 0], &[(0x01, &MAC), (0x0b, b"Front door")]);
        for length in 0..bytes.len() {
            assert_eq!(read(&bytes[..length]), None, "{length}");
        }
        // The length of the last field is too large.
        let mut long = answer([1, 0], &[(0x01, &MAC), (0x0b, b"Front")]);
        let at = long.len() - 6;
        long[at] = 200;
        let reply = read(&long).unwrap_or_default();
        assert_eq!(reply.mac.as_deref(), Some("02005eaa0040"));
        assert_eq!(reply.name, None);
    }

    #[test]
    fn an_address_nobody_has_set_is_none() {
        let reply = read(&answer([1, 0], &[(0x01, &[0; 6])])).unwrap_or_default();
        assert_eq!(reply.mac, None);
    }
}
