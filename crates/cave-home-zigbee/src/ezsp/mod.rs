// SPDX-License-Identifier: Apache-2.0
//! EZSP, the `EmberZNet` Serial Protocol: how a hub speaks to a radio stick of
//! Silicon Labs, such as the Sonoff ZBDongle-E or an SMLIGHT SLZB in its
//! network mode.
//!
//! From the line upwards:
//! - [`port`] — a serial port or a socket.
//! - [`ash`]  — the frames on it, with their check values.
//! - [`link`] — numbers, acknowledgements, repeats and resets.
//! - [`ncp`]  — commands with their answers, and callbacks.
//!
//! [`commands`] and [`frame`] are the first, smaller model of single frames.
//! [`ncp`] does not use them.

pub mod ash;
pub mod commands;
pub mod frame;
pub mod link;
pub mod ncp;
pub mod wire;

pub use cave_home_stick_port as port;

pub use ash::{AshFrame, AshFramer};
pub use commands::{EzspCommand, EzspNetworkParameters, EzspResponse};
pub use frame::{EzspFrame, EzspFrameControl};
