// SPDX-License-Identifier: Apache-2.0
//! `cave-home-vacuum` — robot vacuums in the home, without a cloud (ADR-017).
//!
//! - [`valetudo`] is the adapter: robots with Valetudo, at their address or on
//!   the household's broker, as devices of the running home (ADR-035).
//! - The other modules are decisions and words about a robot that need no robot.
//!
//! # What the adapter uses of the other modules, and what not
//!
//! Used: the faults and their sentences ([`error`], [`label`]), [`Lang`], and
//! [`Zone`] with its checked corners.
//!
//! Not used, because the robot decides:
//!
//! - [`machine`] works out the state that follows a command, whether the battery
//!   is enough for a start, and when a robot goes home to charge. The home shows
//!   what a robot says, and changes nothing before that; the robot knows its
//!   battery better, and drives to its dock by itself.
//! - [`fan`] has a fixed list of speeds. Each robot names its own.
//! - The rooms of [`map`] have numbers of 16 bits. Valetudo has words for them.
//!
//! They are for whoever has a robot without such a brain, and stay as they are.
//!
//! # Example
//!
//! ```
//! use cave_home_vacuum::{
//!     Battery, ChargeDirection, Lang, Vacuum, VacuumCommand, VacuumFeatures, VacuumState,
//! };
//!
//! // A map-aware vacuum, resting on its dock, well charged.
//! let battery = Battery::new(90, ChargeDirection::Discharging).unwrap();
//! let mut robot = Vacuum::with_state(VacuumFeatures::full(), VacuumState::Docked, battery);
//!
//! // Ask it to start cleaning.
//! assert_eq!(robot.apply(VacuumCommand::Start), Ok(VacuumState::Cleaning));
//!
//! // The household sees plain words, never a vendor or protocol term.
//! assert_eq!(robot.state().label(Lang::En), "Vacuum is cleaning");
//!
//! // Battery drops low mid-clean: it heads home on its own.
//! let low = Battery::new(15, ChargeDirection::Discharging).unwrap();
//! assert!(robot.update_battery(low));
//! assert_eq!(robot.state(), VacuumState::Returning);
//! ```

pub mod battery;
pub mod error;
pub mod fan;
pub mod label;
pub mod machine;
pub mod map;
pub mod state;
pub mod valetudo;

pub use battery::{Battery, BatteryError, ChargeDirection, DEFAULT_RETURN_THRESHOLD};
pub use error::ErrorCode;
pub use fan::{FanCapability, FanSpeed};
pub use label::Lang;
pub use machine::{CommandError, Vacuum, VacuumFeatures};
pub use map::{Segment, SegmentRequestError, VacuumMap, Zone, ZoneError};
pub use state::{VacuumCommand, VacuumState};
