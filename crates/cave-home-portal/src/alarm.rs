// SPDX-License-Identifier: Apache-2.0
//! What is dangerous at once: smoke, gas and water where none should be.
//!
//! A sensor says which of them it is for by its class. The pages show it above
//! everything else, with what to do, until the sensor says that it is over
//! ([`crate::page::Pages::alarms`]).

use crate::words::{self, Words};

/// The attribute with which a sensor says `false` when what it notices is none.
pub const NO_DANGER: &str = "danger";

/// A danger, the one that takes least time first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Danger {
    Smoke,
    /// Gas that burns.
    Gas,
    /// Gas that nobody smells.
    CarbonMonoxide,
    Water,
}

/// A sensor that has noticed something and has not said that it is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alarm {
    pub danger: Danger,
    /// The id of the sensor, its name and the name of its room.
    pub id: String,
    pub name: String,
    pub room: Option<String>,
}

impl Danger {
    /// All there are, in their order.
    pub const ALL: [Self; 4] = [Self::Smoke, Self::Gas, Self::CarbonMonoxide, Self::Water];

    /// What a sensor of this `class` that is on has noticed, of the device
    /// classes of Home Assistant
    /// (`homeassistant/components/binary_sensor/const.py`,
    /// `BinarySensorDeviceClass`, release 2026.12.3). `None` if that can wait.
    ///
    /// `moisture` is whatever is wet, and `gas` any gas. A sensor for rain, for the
    /// soil of a garden or for stale air has one of them as well, and says
    /// [`NO_DANGER`].
    #[must_use]
    pub fn of_class(class: &str) -> Option<Self> {
        match class {
            "smoke" => Some(Self::Smoke),
            "gas" => Some(Self::Gas),
            "carbon_monoxide" => Some(Self::CarbonMonoxide),
            "moisture" => Some(Self::Water),
            _ => None,
        }
    }

    /// What it is, and what to do.
    pub(crate) const fn words(self) -> [Words; 2] {
        match self {
            Self::Smoke => [words::SMOKE, words::SMOKE_NEXT],
            Self::Gas => [words::GAS, words::GAS_NEXT],
            Self::CarbonMonoxide => [words::MONOXIDE, words::MONOXIDE_NEXT],
            Self::Water => [words::WATER, words::WATER_NEXT],
        }
    }
}
