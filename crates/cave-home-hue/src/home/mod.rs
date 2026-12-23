// SPDX-License-Identifier: Apache-2.0
//! The lamps, sensors and buttons of Hue bridges in the home.
//!
//! The home looks for a bridge ([`find_bridges`]), a person presses the button
//! on it and the home is paired with it ([`PairedBridge::pair`]), once. From
//! then on [`HueDevices::start`] brings everything the bridge knows into the
//! home, keeps it up to date, and passes on what the home asks for, until
//! [`HueDevices::stop`]. A house may have several bridges.
//!
//! ```no_run
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_hue::home::{HueConfig, HueDevices, Language, PairedBridge};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let config = HueConfig {
//!     data_dir: "/var/lib/cave-home".into(),
//!     language: Language::English,
//! };
//! // Once, when somebody has pressed the button:
//! if let Err(error) = PairedBridge::pair(&config.data_dir, "192.0.2.10").await {
//!     println!("{}", error.message(config.language));
//! }
//! // At every start:
//! let home = Home::start(HomeConfig { data_dir: config.data_dir.clone() })?;
//! let hue = HueDevices::start(&config, &home)?;
//! // ...
//! hue.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! What the home shows of a lamp, a sensor or a button is what Home Assistant
//! shows of it, release 2026.5.2 (`components/hue/v2`, Apache-2.0).
//!
//! - `bridges`: which bridges there are, each with a connection of its own.
//! - `claims`: which bridge has what.
//! - `devices`: a connection, from its start to its stop.
//! - `finding`: which bridges there are, and where.
//! - `view`: what the bridge knows, as things of the home. It decides nothing
//!   by what was there before.
//! - `shown`: the difference between that and what the home has already.
//! - `scenes`: the scenes of the Hue app, and the way to choose one.
//! - `link`: commands, one after the other and not too many of them.

mod bridges;
mod claims;
mod devices;
mod finding;
mod light;
mod link;
pub mod pairing;
mod scenes;
mod shown;
mod view;
mod words;

pub use bridges::{BridgeState, HueDevices};
pub use devices::{HueConfig, HueStatus};
pub use finding::{FindError, FoundBridge, ask_hue_for_bridges, find_bridges};
pub use pairing::{PairedBridge, PairingError, StoredError, digits};
pub use words::Language;

#[cfg(test)]
mod tests;
