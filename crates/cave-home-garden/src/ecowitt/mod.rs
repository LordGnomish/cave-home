// SPDX-License-Identifier: Apache-2.0
//! Weather stations and gateways of Ecowitt.
//!
//! A station measures, and sends what it has to an address in the house, a form over
//! HTTP, every minute or so. Nobody asks it for anything, and nothing leaves the
//! house. Whoever has the address hands the fields of each message to
//! a [`Listener`]; this module knows what they mean, and which entities of the
//! home they are.
//!
//! They are those that Home Assistant 2026.12.3 has in a home with metric units, with
//! its library `aioecowitt` 2026.6.0 (both Apache-2.0): the same ids, names, units and
//! states. A station that says nothing for [`SILENT_AFTER`] is not available, and
//! neither is a sensor that the station says nothing of: that it is calm and dry
//! outside is something that somebody has to say.

mod message;
mod sensors;
mod shown;
mod stations;
mod worked_out;

pub use message::Heard;
pub use stations::{GONE_AFTER, Listener, MOST_STATIONS, SILENT_AFTER, Stations, StationsConfig};

/// What the home calls this family.
const PLATFORM: &str = "ecowitt";

/// The target of what goes to the log.
const LOG: &str = "cave_home_garden::ecowitt";
