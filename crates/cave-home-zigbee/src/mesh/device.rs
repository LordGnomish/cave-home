// SPDX-License-Identifier: Apache-2.0
//! What the hub knows about a device of its network.

use serde::{Deserialize, Serialize};

use super::Eui64;

/// A device, with what it has told about itself.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Device {
    pub address: Eui64,
    /// Its address in the network at the moment. It gets another one now and
    /// then.
    pub short: u16,
    pub kind: Kind,
    /// `ManufacturerName` and `ModelIdentifier` of its Basic cluster.
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub endpoints: Vec<Endpoint>,
    pub stage: Stage,
    /// Whether it has said that it leaves.
    pub left: bool,
}

/// What a device is in the network (Zigbee R23, 2.3.2.3.1 and 2.3.2.3.7).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// It passes on messages of others.
    Router,
    /// It listens all the time ("receiver on when idle").
    Awake,
    /// It sleeps, and can be reached only right after it has said something.
    Sleepy,
}

/// How far the hub and a device have got to know each other.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Only its addresses are known.
    New,
    /// It has told what it is.
    Described,
    /// And it has been told what to report, and to whom.
    Configured,
}

/// One of the things a device is (Zigbee R23, 2.3.2.5).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Endpoint {
    pub id: u8,
    pub profile: u16,
    pub device_type: u16,
    /// The clusters it serves: a lamp serves On/Off.
    pub inputs: Vec<u16>,
    /// The clusters it uses: a button uses On/Off.
    pub outputs: Vec<u16>,
    /// `ZoneType` of its IAS Zone cluster, and the number the hub gave it.
    pub zone: Option<Zone>,
    /// What its Color Control cluster can do.
    pub colour: Option<Colour>,
    /// What its Window Covering, Thermostat and Door Lock clusters can do.
    #[serde(default)]
    pub cover: Option<Covering>,
    #[serde(default)]
    pub climate: Option<Thermostat>,
    #[serde(default)]
    pub lock: Option<DoorLock>,
    /// Whether its Poll Control cluster was told where the hub is.
    #[serde(default)]
    pub checks_in: bool,
}

/// A blind, a curtain or an awning (ZCL revision 8, 7.4.2.1.2).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Covering {
    /// `WindowCoveringType`.
    pub kind: u8,
    /// `ConfigStatus`.
    pub status: u8,
}

impl Covering {
    /// Whether it goes up and down, or to the side.
    #[must_use]
    pub const fn lifts(self) -> bool {
        !matches!(self.kind, 0x06 | 0x07)
    }

    /// Whether it turns its slats.
    #[must_use]
    pub const fn tilts(self) -> bool {
        matches!(self.kind, 0x06..=0x08)
    }

    /// Whether it knows how far down it is ("Closed Loop").
    #[must_use]
    pub const fn knows_lift(self) -> bool {
        self.lifts() && self.status & 0x08 != 0
    }

    /// Whether it knows how far its slats are turned.
    #[must_use]
    pub const fn knows_tilt(self) -> bool {
        self.tilts() && self.status & 0x10 != 0
    }
}

/// Something that heats or cools (ZCL revision 8, 6.3.2.2).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Thermostat {
    /// `ControlSequenceOfOperation`.
    pub sequence: u8,
    /// The lowest and the highest temperature it can be set to when it heats, in
    /// hundredths of a degree.
    pub heat: (i16, i16),
    /// The same when it cools.
    pub cool: (i16, i16),
}

impl Thermostat {
    #[must_use]
    pub const fn heats(self) -> bool {
        !matches!(self.sequence, 0x00 | 0x01)
    }

    #[must_use]
    pub const fn cools(self) -> bool {
        !matches!(self.sequence, 0x02 | 0x03)
    }
}

/// The lock of a door (ZCL revision 8, 7.3).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DoorLock {
    /// Whether it has a state. Some devices have the cluster and are no locks.
    pub has_state: bool,
    /// Whether it obeys only with a code.
    pub needs_code: bool,
    /// Whether it has agreed to say when it is locked and unlocked.
    pub reports: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Zone {
    pub kind: u16,
    pub number: u8,
}

/// What the Color Control cluster of a lamp can do (ZCL revision 8, 5.2.2.2).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Colour {
    /// `ColorCapabilities`.
    pub capabilities: u16,
    /// The coldest white it has, in mired.
    pub coldest: u16,
    /// The warmest white it has, in mired.
    pub warmest: u16,
}

impl Colour {
    /// Whether it takes a colour as a point of the CIE diagram.
    #[must_use]
    pub const fn has_xy(self) -> bool {
        self.capabilities & 0x08 != 0
    }

    /// Whether it takes a colour as a hue and a saturation.
    #[must_use]
    pub const fn has_hs(self) -> bool {
        self.capabilities & 0x01 != 0
    }

    /// Whether it can run through its colours by itself.
    #[must_use]
    pub const fn has_loop(self) -> bool {
        self.capabilities & 0x04 != 0
    }

    #[must_use]
    pub const fn has_temperature(self) -> bool {
        self.capabilities & 0x10 != 0
    }
}

/// The short address of a device that has none (IEEE 802.15.4,
/// `macShortAddress`). Nothing is sent there.
pub const NOWHERE: u16 = 0xfffe;

impl Device {
    /// A device of which nothing is known but its addresses.
    #[must_use]
    pub const fn new(address: Eui64, short: u16) -> Self {
        Self {
            address,
            short,
            kind: Kind::Awake,
            manufacturer: None,
            model: None,
            endpoints: Vec::new(),
            stage: Stage::New,
            left: false,
        }
    }

    /// Whether it can be reached only right after it has said something.
    #[must_use]
    pub const fn is_sleepy(&self) -> bool {
        matches!(self.kind, Kind::Sleepy)
    }

    /// Whether it has told what it is.
    #[must_use]
    pub const fn is_described(&self) -> bool {
        matches!(self.stage, Stage::Described | Stage::Configured)
    }

    /// The first endpoint that serves `cluster`.
    #[must_use]
    pub fn serving(&self, cluster: u16) -> Option<&Endpoint> {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.serves(cluster))
    }

    #[must_use]
    pub fn endpoint(&self, id: u8) -> Option<&Endpoint> {
        self.endpoints.iter().find(|endpoint| endpoint.id == id)
    }
}

impl Endpoint {
    #[must_use]
    pub fn serves(&self, cluster: u16) -> bool {
        self.inputs.contains(&cluster)
    }

    #[must_use]
    pub fn uses(&self, cluster: u16) -> bool {
        self.outputs.contains(&cluster)
    }
}
