// SPDX-License-Identifier: Apache-2.0
// Portions of zha (Apache-2.0): copyright the authors of zha
//! Locks that somebody has: what each of them has told about itself.
//!
//! The facts are from the diagnostics that people have sent to the project ZHA
//! (<https://github.com/zigpy/zha>, Apache-2.0), release 2.5.2 of 2026, in
//! `tests/data/devices/`: endpoints, clusters, and the values of attributes. Which
//! file it is stands at each of them. Addresses and names are made up here.
//!
//! What a file does not say, nobody knows from it: whether the device takes the
//! order to report, how long its motor runs, and how it answers a wrong code. The
//! tests try both ways where it matters.

use crate::devices::{Device, Endpoint};

/// A device as it was captured.
pub struct Captured {
    /// The file it is from.
    pub file: &'static str,
    /// The name it gives itself, which is made up here.
    pub name: String,
    pub device: Device,
    /// The endpoint with the lock.
    pub endpoint: u8,
    /// What the home has to say about it: `None` for something that is no lock.
    pub state: Option<&'static str>,
}

/// Cluster, attribute, data type, value.
type Fact = (u16, u16, u8, &'static [u8]);

fn captured(
    (address, name, file): (u64, &str, &'static str),
    (id, kind, inputs, outputs): (u8, u16, &[u16], &[u16]),
    facts: &[Fact],
    state: Option<&'static str>,
) -> Captured {
    let endpoint = Endpoint {
        id,
        profile: 0x0104,
        kind,
        inputs: inputs.to_vec(),
        outputs: outputs.to_vec(),
    };
    let mut device = Device::plain(address, name, vec![endpoint]);
    for (cluster, attribute, data_type, value) in facts {
        let place = (id, *cluster, *attribute);
        device
            .attributes
            .insert(place, (*data_type, value.to_vec()));
    }
    Captured {
        file,
        name: name.to_owned(),
        device,
        endpoint: id,
        state,
    }
}

/// Six devices with the cluster of a lock, each of another maker. None of the locks has an
/// answer to whether it wants a code (`RequirePINForRFOperation`).
#[must_use]
pub fn locks(first: u64) -> Vec<Captured> {
    let mut found = vec![
        // Kwikset. It would tell of everything that happens at its keypad.
        captured(
            (
                first,
                "Keypad lock",
                "kwikset-smartcode-convert-gen1-0x30a07a06.json",
            ),
            (
                2,
                0x000a,
                &[0, 1, 3, 4, 5, 9, 0x20, 0x101, 0x402, 0xb05, 0xfdbd],
                &[0x0a, 0x19],
            ),
            &[
                (0x0001, 0x0021, 0x20, &[200]),
                (0x0101, 0x0000, 0x30, &[1]),
                (0x0101, 0x0001, 0x30, &[2]),
                (0x0101, 0x0041, 0x19, &[0xff, 0xff]),
                (0x0101, 0x0045, 0x19, &[0xff, 0xff]),
            ],
            Some("locked"),
        ),
        // Yale. It has room for 250 codes and locks itself after two minutes.
        captured(
            (first + 1, "Front lock", "yale-yrd256-tsdb-0x0105002b.json"),
            (
                1,
                0x000a,
                &[0, 1, 3, 9, 0x0a, 0x20, 0x101, 0xb05],
                &[0x0a, 0x19],
            ),
            &[
                (0x0001, 0x0021, 0x20, &[130]),
                (0x0101, 0x0000, 0x30, &[1]),
                (0x0101, 0x0001, 0x30, &[0]),
                (0x0101, 0x0011, 0x21, &[250, 0]),
                (0x0101, 0x0012, 0x21, &[250, 0]),
                (0x0101, 0x0023, 0x23, &[120, 0, 0, 0]),
                (0x0101, 0x002a, 0x10, &[0]),
                (0x0101, 0x0034, 0x30, &[0]),
            ],
            Some("locked"),
        ),
        // Onesti. The only one here that listens all the time.
        captured(
            (
                first + 2,
                "Handle lock",
                "onesti-products-as-nimlypro-0x00000000.json",
            ),
            (11, 0x000a, &[0, 1, 3, 5, 4, 0x101, 0xfea2], &[0x19]),
            &[
                (0x0001, 0x0021, 0x20, &[200]),
                (0x0101, 0x0000, 0x30, &[1]),
                (0x0101, 0x0023, 0x23, &[0, 0, 0, 0]),
                (0x0101, 0x0024, 0x20, &[1]),
            ],
            Some("locked"),
        ),
        // Level Home. Its bolt was not fully out when somebody looked.
        captured(
            (first + 3, "Hidden lock", "level-home-b2-0x0300001a.json"),
            (10, 0x000a, &[0, 1, 3, 0x20, 0x101], &[]),
            &[
                (0x0001, 0x0021, 0x20, &[100]),
                (0x0101, 0x0000, 0x30, &[0]),
                (0x0101, 0x0001, 0x30, &[0]),
                (0x0101, 0x0002, 0x10, &[1]),
                (0x0101, 0x0023, 0x23, &[0, 0, 0, 0]),
                (0x0101, 0x0024, 0x20, &[1]),
            ],
            Some("unlocked"),
        ),
        // Yunding.
        captured(
            (first + 4, "Yard lock", "yunding-ford.json"),
            (
                1,
                0x000a,
                &[0, 1, 3, 0x20, 0x101, 0xb05, 0xfc00],
                &[0x0a, 0x19, 0xfc00],
            ),
            &[(0x0001, 0x0021, 0x20, &[200]), (0x0101, 0x0000, 0x30, &[2])],
            Some("unlocked"),
        ),
    ];
    found.push(shaker(first + 5));
    for (place, lock) in found.iter_mut().enumerate() {
        lock.device.sleepy = place != 2;
    }
    // The lock of Level Home has another endpoint, for its updates.
    found[3].device.endpoints.insert(
        0,
        Endpoint {
            id: 5,
            profile: 0x0104,
            kind: 0xfff0,
            inputs: vec![0],
            outputs: vec![0x19],
        },
    );
    found
}

/// Aqara. It feels vibrations, has the cluster of a lock for something of its maker,
/// and no state of a lock.
fn shaker(address: u64) -> Captured {
    captured(
        (
            address,
            "Shaker",
            "aqara-lumi-vibration-agl002-0x00000015.json",
        ),
        (1, 0x0402, &[0x101, 0x0c, 6, 3, 0, 0xfcc0], &[0x0a, 0x19]),
        &[],
        None,
    )
}
