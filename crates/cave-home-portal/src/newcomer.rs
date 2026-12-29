// SPDX-License-Identifier: Apache-2.0
//! What the hub has found and is not in the home yet, in words of the home.
//!
//! What a device speaks is nothing for a page (ADR-007). So two that a person
//! would call the same are one [`Sort`], and what is left of the difference is what
//! somebody has to do for them ([`Needs`]).

use crate::words::{self, Words};

/// What the hub knows about the devices around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Search {
    /// Nobody looks, because the settings of the hub say so.
    Off,
    /// The hub has not looked yet.
    NotYet,
    /// What is new, in the order of the page.
    Found(Vec<NewDevice>),
}

/// A device that is not in the home yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDevice {
    /// What the hub calls it, for the form that adds it.
    pub id: String,
    pub sort: Sort,
    /// What it calls itself.
    pub name: Option<String>,
    pub needs: Needs,
    /// Whether somebody can add it on the page.
    pub can_be_added: bool,
}

/// What a device is for the people of the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sort {
    HueBridge,
    Lights,
    /// Lamps, sockets, sensors and the like, which do not say which of them they
    /// are.
    Device,
    /// The switches and blinds that are built into the house.
    Building,
    Inverter,
    RobotVacuum,
    Doorbell,
    Camera,
    /// What makes the Wi-Fi, and what it is managed with.
    NetworkDevice,
    /// By this the hub reaches lamps and sensors without Wi-Fi.
    RadioStick,
}

impl Sort {
    pub const ALL: [Self; 10] = [
        Self::HueBridge,
        Self::Lights,
        Self::Device,
        Self::Building,
        Self::Inverter,
        Self::RobotVacuum,
        Self::Doorbell,
        Self::Camera,
        Self::NetworkDevice,
        Self::RadioStick,
    ];

    pub(crate) const fn words(self) -> Words {
        match self {
            Self::HueBridge => words::HUE_BRIDGE,
            Self::Lights => words::LIGHTS,
            Self::Device => words::SMALL_DEVICE,
            Self::Building => words::BUILDING,
            Self::Inverter => words::INVERTER,
            Self::RobotVacuum => words::ROBOT_VACUUM,
            Self::Doorbell => words::DOORBELL,
            Self::Camera => words::CAMERA,
            Self::NetworkDevice => words::NETWORK_DEVICE,
            Self::RadioStick => words::RADIO_STICK,
        }
    }
}

/// What somebody has to do or to have, besides adding the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Needs {
    Nothing,
    /// To press the button on it.
    Button,
    /// The code on its label.
    Code,
    /// The name and the password that open it.
    SignIn,
    /// The key that whoever has set it up has given it.
    Key,
    /// It signs in by itself, once the hub stands in its settings, which are at this
    /// address.
    ItsSettings(String),
    /// The home has no part for it yet.
    NewerHub,
}

impl Needs {
    const fn words(&self) -> Option<Words> {
        match self {
            // Its link says it.
            Self::Nothing | Self::ItsSettings(_) => None,
            Self::Button => Some(words::NEEDS_THE_BUTTON),
            Self::Code => Some(words::NEEDS_THE_CODE),
            Self::SignIn => Some(words::NEEDS_ITS_PASSWORD),
            Self::Key => Some(words::NEEDS_ITS_KEY),
            Self::NewerHub => Some(words::NEEDS_A_NEWER_HUB),
        }
    }
}

impl NewDevice {
    /// What somebody has to do, or to have.
    pub(crate) const fn words(&self) -> Option<Words> {
        match self.needs {
            Needs::Button if self.can_be_added => Some(words::PRESS_AND_ADD),
            _ => self.needs.words(),
        }
    }

    /// Whether somebody has to go to the hub itself for it.
    pub(crate) const fn is_added_at_the_hub(&self) -> bool {
        !self.can_be_added && !matches!(self.needs, Needs::ItsSettings(_) | Needs::NewerHub)
    }
}
