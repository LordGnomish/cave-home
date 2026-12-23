// SPDX-License-Identifier: Apache-2.0
//! The questions about a device that every device answers — Zigbee R23
//! (05-3474-23), 2.4.3 and 2.4.4. An answer has the cluster of its question
//! with the highest bit set, and starts with the same sequence number and a
//! status.

use super::Eui64;
use super::device::{Endpoint, Kind};
use crate::ezsp::wire::{Reader, Writer};

/// The bit that makes the cluster of a question that of its answer (2.4.4).
pub const ANSWER: u16 = 0x8000;

/// The clusters of the questions.
pub mod cluster {
    pub const IEEE_ADDR: u16 = 0x0001;
    pub const NODE_DESC: u16 = 0x0002;
    pub const SIMPLE_DESC: u16 = 0x0004;
    pub const ACTIVE_EP: u16 = 0x0005;
    pub const DEVICE_ANNCE: u16 = 0x0013;
    pub const BIND: u16 = 0x0021;
    pub const MGMT_LEAVE: u16 = 0x0034;
    pub const MGMT_PERMIT_JOINING: u16 = 0x0036;
}

/// 2.4.3.1.2: the long address alone, without those of its children.
pub fn ieee_addr(sequence: u8, short: u16) -> Vec<u8> {
    Writer::default().u8(sequence).u16(short).u8(0).u8(0).0
}

/// 2.4.3.1.3 and 2.4.3.1.6: node descriptor and active endpoints.
pub fn about(sequence: u8, short: u16) -> Vec<u8> {
    Writer::default().u8(sequence).u16(short).0
}

/// 2.4.3.1.5
pub fn simple_desc(sequence: u8, short: u16, endpoint: u8) -> Vec<u8> {
    Writer::default().u8(sequence).u16(short).u8(endpoint).0
}

/// 2.4.3.2.2: have `source` send what `cluster` of its endpoint says to
/// `destination`.
pub fn bind(
    sequence: u8,
    source: Eui64,
    source_endpoint: u8,
    cluster: u16,
    destination: Eui64,
    destination_endpoint: u8,
) -> Vec<u8> {
    Writer::default()
        .u8(sequence)
        .u64(source.0)
        .u8(source_endpoint)
        .u16(cluster)
        // A long address and an endpoint.
        .u8(0x03)
        .u64(destination.0)
        .u8(destination_endpoint)
        .0
}

/// 2.4.3.3.5: leave, and do not come back.
pub fn leave(sequence: u8, address: Eui64) -> Vec<u8> {
    Writer::default().u8(sequence).u64(address.0).u8(0).0
}

/// 2.4.3.3.7
pub fn permit_joining(sequence: u8, seconds: u8) -> Vec<u8> {
    Writer::default().u8(sequence).u8(seconds).u8(1).0
}

/// 2.4.3.1.11: a device has a new address.
pub struct Announcement {
    pub short: u16,
    pub address: Eui64,
    pub kind: Kind,
}

impl Announcement {
    pub fn read(message: &[u8]) -> Option<Self> {
        let mut reader = Reader(message.get(1..)?);
        Some(Self {
            short: reader.u16()?,
            address: Eui64(reader.u64()?),
            kind: kind(false, reader.u8()?),
        })
    }
}

/// What is behind the status of an answer, if that is success.
fn success(answer: &[u8]) -> Option<Reader<'_>> {
    match answer {
        [_, 0, rest @ ..] => Some(Reader(rest)),
        _ => None,
    }
}

/// The answer to [`bind`].
pub fn is_success(answer: &[u8]) -> bool {
    success(answer).is_some()
}

/// The long address in the answer to [`ieee_addr`].
pub fn address_in(answer: &[u8]) -> Option<Eui64> {
    success(answer)?.u64().map(Eui64)
}

/// 2.3.2.3: what the node descriptor says about the device in the network.
pub fn node_kind(answer: &[u8]) -> Option<Kind> {
    let mut reader = success(answer)?;
    reader.u16()?;
    let logical_type = reader.u8()? & 0x07;
    reader.u8()?;
    // 0 is a coordinator and 1 a router.
    Some(kind(logical_type <= 1, reader.u8()?))
}

/// 2.3.2.3.7: bit 3 of the capabilities is "receiver on when idle".
const fn kind(router: bool, capabilities: u8) -> Kind {
    if router {
        Kind::Router
    } else if capabilities & 0x08 == 0 {
        Kind::Sleepy
    } else {
        Kind::Awake
    }
}

/// The endpoints in the answer of 2.4.4.2.6.
pub fn endpoints(answer: &[u8]) -> Option<Vec<u8>> {
    let mut reader = success(answer)?;
    reader.u16()?;
    let count = reader.u8()?;
    Some(reader.bytes(count.into())?.to_vec())
}

/// The endpoint in the answer of 2.4.4.2.5.
pub fn endpoint(answer: &[u8]) -> Option<Endpoint> {
    let mut reader = success(answer)?;
    reader.u16()?;
    reader.u8()?;
    let id = reader.u8()?;
    let profile = reader.u16()?;
    let device_type = reader.u16()?;
    reader.u8()?;
    let mut clusters = || {
        let count = reader.u8()?;
        (0..count).map(|_| reader.u16()).collect::<Option<Vec<_>>>()
    };
    let inputs = clusters()?;
    let outputs = clusters()?;
    Some(Endpoint {
        id,
        profile,
        device_type,
        inputs,
        outputs,
        zone: None,
        colour: None,
    })
}
