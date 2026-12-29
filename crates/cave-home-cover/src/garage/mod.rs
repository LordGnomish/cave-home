// SPDX-License-Identifier: Apache-2.0
//! A garage door with an `OpenGarage` in the home: the door, the car, and what
//! else the device measures.
//!
//! The questions and answers are those of the public documentation of the API
//! (<https://opengarage.github.io/OpenGarage-Firmware/1.2.7/api/>), and how it
//! looks in a home is from the integration `opengarage` of Home Assistant
//! (Apache-2.0). The releases stand in `parity.manifest.toml`. The firmware is
//! GPL and was not opened.
//!
//! The door moves only when somebody asks for exactly it. The home says `open`
//! or `close` and never presses the button of the device, which would turn a
//! door that closes round again. It looks at the door before, and gives no
//! order twice.
//!
//! An order to close goes out only when the device says that the way in front
//! of the door is clear. A device that says nothing of the way — no sensor, or
//! one that has failed — is not known, and after a new start nobody can know
//! it, so no order to close goes out then either. Opening is never refused
//! because of the way.
//!
//! ```no_run
//! use cave_home_cover::garage::{Garage, GarageConfig, Key};
//!
//! # async fn run(home: cave_home_hub::Home) -> Result<(), Box<dyn std::error::Error>> {
//! let key = Key::new("the key of the device").ok_or("no key")?;
//! let garage = Garage::start(&GarageConfig::new("192.0.2.40", key), &home)?;
//! // … the door is in `home.states()` a moment later
//! garage.stop().await;
//! # Ok(())
//! # }
//! ```

mod door;
mod line;
mod things;

use std::time::Duration;
use thiserror::Error;

pub use door::Garage;
pub use line::Key;
pub use things::PLATFORM;

/// The settings of one device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GarageConfig {
    /// Where it is in the home network: an address or a name.
    pub host: String,
    pub port: u16,
    pub key: Key,
    /// What the door is called in the home, `None` for the name the device has.
    pub name: Option<String>,
    pub pace: Pace,
}

impl GarageConfig {
    /// The settings for the device at `host`.
    pub fn new(host: impl Into<String>, key: Key) -> Self {
        Self {
            host: host.into(),
            port: 80,
            key,
            name: None,
            pace: Pace::default(),
        }
    }
}

/// How often and how soon something is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// How often the device is asked, and how often while the door moves.
    pub ask: Duration,
    pub ask_soon: Duration,
    /// The longest pause while it is away.
    pub longest_pause: Duration,
    /// How long it has for an answer.
    pub answer: Duration,
    /// How long the door has to be where it was to go. The device may sound for
    /// up to ten seconds before the door moves.
    pub travel: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            // As Home Assistant (`coordinator.py`).
            ask: Duration::from_secs(5),
            ask_soon: Duration::from_secs(1),
            longest_pause: Duration::from_secs(60),
            answer: Duration::from_secs(10),
            travel: Duration::from_secs(60),
        }
    }
}

/// How things are with the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GarageStatus {
    /// It has not answered yet since the start.
    Connecting,
    Connected,
    /// It does not answer. It is tried again and again.
    Away,
    /// What is at its address is something else, or another device.
    OtherDevice,
    /// The home has been stopped.
    Stopped,
}

impl GarageStatus {
    /// What is the matter and what to do about it, `None` if there is nothing
    /// to do.
    #[must_use]
    pub const fn message(self) -> Option<&'static str> {
        match self {
            Self::Connecting | Self::Connected | Self::Stopped => None,
            Self::Away => Some(
                "the OpenGarage at your garage door does not answer — check that it has power and \
                 that its address is right",
            ),
            Self::OtherDevice => Some(
                "what is at the address of your OpenGarage is something else — check the address",
            ),
        }
    }
}

/// Why it does not start.
#[derive(Debug, Error)]
pub enum GarageError {
    #[error("`{0}` is no address of an OpenGarage")]
    Address(String),
    /// There is no way to speak HTTP on this computer.
    #[error("your OpenGarage cannot be spoken to: {0}")]
    NoWay(String),
}
