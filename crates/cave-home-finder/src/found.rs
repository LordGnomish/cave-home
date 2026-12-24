// SPDX-License-Identifier: Apache-2.0
//! What the finder tells the home.

use crate::kind::Kind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

/// Where a device is: what its adapter has to be told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// In the network. The best address is first; one that is only valid in
    /// one network (`fe80::…`) has the number of that network with it.
    Network(Vec<SocketAddr>),
    /// At a USB port, with the path to open. It stays the same when the stick
    /// is put into another port, if the system has such a path.
    Stick(PathBuf),
}

/// What the home thinks of a device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    #[default]
    New,
    /// The home has it already.
    AtHome,
    /// Somebody has said that it is of no interest.
    Ignored,
}

/// A device that is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// What the finder calls it, for [`Finder::ignore`](crate::Finder::ignore).
    /// It stays the same as long as the device is there, and over a restart.
    pub id: String,
    pub kind: Kind,
    /// What the device calls itself. Many have no name of their own; then
    /// [`Kind::name`] is a good one.
    pub name: Option<String>,
    pub model: Option<String>,
    /// What the adapter knows it by: for most devices the hardware address
    /// without `:`, in small letters.
    pub unique_id: String,
    pub place: Place,
    /// What else an adapter wants to know. The keys:
    ///
    /// - `host`: the name of the device in the network, as in `boiler.local`
    /// - `needs_key`: `yes` if an `ESPHome` device only talks with its key
    /// - `version`: of its software
    /// - `generation`: of a Shelly
    /// - `discriminator`, `maker_and_product`, `device_type`: of a new Matter
    ///   device, as it announces them
    /// - `category`: of an accessory for Apple Home
    /// - `has_a_home`: `yes` if such an accessory belongs to somebody already
    /// - `individual_address`: of a KNX gateway on its line
    /// - `place`: where a printer says it is
    /// - `maker`: of a stick
    /// - `radio`: of a Zigbee stick that the home cannot talk to yet, `znp`,
    ///   `deconz` or `zigate`
    /// - `unit`: the number an inverter answers to, if it is not 1
    pub details: BTreeMap<String, String>,
    /// In what other ways the same device was seen.
    pub also: Vec<Kind>,
    pub standing: Standing,
    /// Whether it was seen since the start. One that was there before the
    /// restart is in the list at once, and has ten minutes to show itself.
    pub is_here: bool,
}

impl Found {
    /// Whether to ask the family about it.
    #[must_use]
    pub fn is_new(&self) -> bool {
        self.standing == Standing::New && self.is_here && self.kind.can_be_taken_in()
    }
}

/// Something the home has already.
///
/// An id is the best, because it stays; without one, an address or a path. A kind alone stands for all devices of that kind,
/// and together with something else both have to fit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Known {
    pub kind: Option<Kind>,
    /// A unique id, a hardware address or a serial number, in any notation.
    pub id: Option<String>,
    /// Where its adapter reaches it now.
    pub addresses: Vec<IpAddr>,
    /// The path of a stick.
    pub path: Option<PathBuf>,
}

/// What has happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Somebody at home should hear of this device: it is a new one that the home
    /// can take in. This is said once for each device, however often it goes and
    /// comes and the hub is started again. It follows `Came` or `Changed`.
    New(Found),
    /// A device is there. Whether it is a new one says its `standing`.
    Came(Found),
    /// It says something else about itself, or its standing is another.
    Changed(Found),
    /// A device that the home has is at another address, and not at `from` any
    /// more. This is said once for each new address.
    ///
    /// This is a hint and no proof: whoever follows it looks whether the same
    /// device answers there, as Home Assistant does.
    Moved { found: Found, from: Vec<IpAddr> },
    /// It has said goodbye, or was not heard for too long. This is how it was.
    Gone(Found),
    /// More has happened than was kept for a reader that slow:
    /// [`Finder::list`](crate::Finder::list) has what is there now.
    Missed,
}
