// SPDX-License-Identifier: Apache-2.0
//! The lamps, sensors and buttons of a Hue bridge in the home.

pub mod pairing;
mod words;

pub use pairing::{PairedBridge, PairingError, StoredError};
pub use words::Language;

#[cfg(test)]
mod tests;
