// SPDX-License-Identifier: Apache-2.0
//! Searching for KNX gateways (KNXnet/IP: KNX standard 3/8/2, 7.6).

use crate::text::{clean, hex_of};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};

/// Where gateways listen.
pub const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 23, 12), 3671);

/// The head of every message: its length and the version.
const HEAD: [u8; 2] = [0x06, 0x10];
const SEARCH_REQUEST: [u8; 2] = [0x02, 0x01];
const SEARCH_RESPONSE: [u8; 2] = [0x02, 0x02];
/// UDP over IPv4, in front of an address.
const UDP: u8 = 0x01;
const DEVICE_INFO: u8 = 0x01;

/// A gateway that has answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gateway {
    /// Where to open a connection.
    pub place: SocketAddr,
    pub name: Option<String>,
    /// The serial number that KNX has given it.
    pub serial: String,
    pub mac: String,
    /// Its address on the KNX line, as in `1.1.250`.
    pub individual_address: String,
}

/// "Who is there? Answer to `own`."
pub fn search(own: SocketAddrV4) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(14);
    bytes.extend(HEAD);
    bytes.extend(SEARCH_REQUEST);
    bytes.extend(14_u16.to_be_bytes());
    bytes.extend([8, UDP]);
    bytes.extend(own.ip().octets());
    bytes.extend(own.port().to_be_bytes());
    bytes
}

/// The gateway that has sent this from `from`; none if it is something else.
/// The address is that of the sender, whatever the message says.
pub fn read(bytes: &[u8], from: IpAddr) -> Option<Gateway> {
    let rest = bytes.strip_prefix(&HEAD)?.strip_prefix(&SEARCH_RESPONSE)?;
    let (length, rest) = rest.split_first_chunk::<2>()?;
    if usize::from(u16::from_be_bytes(*length)) != bytes.len() {
        return None;
    }
    let (place, mut blocks) = rest.split_first_chunk::<8>()?;
    let [8, UDP, _, _, _, _, high, low] = *place else {
        return None;
    };
    let port = match u16::from_be_bytes([high, low]) {
        0 => GROUP.port(),
        port => port,
    };
    loop {
        let [length, kind, ..] = *blocks else {
            return None;
        };
        let (block, behind) = blocks.split_at_checked(usize::from(length))?;
        if kind == DEVICE_INFO {
            return about(block, SocketAddr::new(from, port));
        }
        if length < 2 {
            return None;
        }
        blocks = behind;
    }
}

/// Length, kind, medium, state, address (2), project (2), serial number (6),
/// group (4), hardware address (6), name (30).
fn about(block: &[u8], place: SocketAddr) -> Option<Gateway> {
    if block.len() != 54 {
        return None;
    }
    let address = u16::from_be_bytes([*block.get(4)?, *block.get(5)?]);
    // ISO 8859-1: each byte is the character of the same number.
    let name: String = block
        .get(24..)?
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| char::from(*byte))
        .collect();
    Some(Gateway {
        place,
        name: clean(&name),
        serial: hex_of(block.get(8..14)?),
        mac: hex_of(block.get(18..24)?),
        individual_address: format!(
            "{}.{}.{}",
            address >> 12,
            address >> 8 & 0x0f,
            address & 0xff
        ),
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testing::at;

    /// What a gateway with this name answers.
    pub fn answer(port: u16, serial: [u8; 6], name: &str) -> Vec<u8> {
        let mut bytes = vec![0x06, 0x10, 0x02, 0x02, 0, 0];
        bytes.extend([8, 1, 198, 51, 100, 99]);
        bytes.extend(port.to_be_bytes());
        bytes.extend([54, 1, 2, 0, 0x11, 0xfa, 0, 0]);
        bytes.extend(serial);
        bytes.extend([224, 0, 23, 12]);
        bytes.extend([0x02, 0, 0x5e, 0xaa, 0, 0x2c_u8.wrapping_add(serial[5])]);
        let mut text: Vec<u8> = name
            .chars()
            .map(|character| u8::try_from(u32::from(character)).unwrap_or(b'?'))
            .collect();
        text.resize(30, 0);
        bytes.extend(text);
        bytes.extend([4, 2, 2, 1]);
        let length = u16::try_from(bytes.len()).unwrap_or(0).to_be_bytes();
        bytes[4..6].copy_from_slice(&length);
        bytes
    }

    #[test]
    fn the_question_says_where_the_answer_goes() {
        let own = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 0x1234);
        let expected = [
            0x06, 0x10, 0x02, 0x01, 0, 14, 8, 1, 192, 0, 2, 1, 0x12, 0x34,
        ];
        assert_eq!(search(own), expected);
    }

    #[test]
    fn a_gateway_answers_with_its_name() {
        let bytes = answer(3671, [0, 0xfa, 1, 2, 3, 4], "Büro oben");
        let gateway = read(&bytes, at("192.0.2.9"));
        assert_eq!(
            gateway,
            Some(Gateway {
                // Not the address in the message.
                place: SocketAddr::new(at("192.0.2.9"), 3671),
                name: Some("Büro oben".to_owned()),
                serial: "00fa01020304".to_owned(),
                mac: "02005eaa0030".to_owned(),
                individual_address: "1.1.250".to_owned(),
            })
        );
    }

    #[test]
    fn a_message_of_another_length_or_kind_is_none() {
        let bytes = answer(3671, [0; 6], "x");
        for length in 0..bytes.len() {
            assert_eq!(read(&bytes[..length], at("192.0.2.9")), None);
        }
        for (place, value) in [(0, 7), (3, 1), (6, 7), (7, 2), (14, 53), (14, 0), (14, 200)] {
            let mut other = bytes.clone();
            other[place] = value;
            assert_eq!(read(&other, at("192.0.2.9")), None, "{place}: {value}");
        }
        let mut longer = bytes;
        longer.push(0);
        assert_eq!(read(&longer, at("192.0.2.9")), None);
    }
}
