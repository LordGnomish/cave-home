// SPDX-License-Identifier: Apache-2.0
//! `cave-home-cover` — awnings, blinds, gates and garage doors (ADR-015).
//!
//! Two adapters bring them into the running home of `cave-home-hub`:
//!
//! - [`somfy`] — what is behind a `TaHoma`, a Connexoon or a `TaHoma` Switch.
//! - [`garage`] — a garage door with an `OpenGarage`.
//!
//! Both speak with the device in the house and not with the internet, and both
//! report only what the device says of itself. No motor moves unless somebody
//! asks for it, and an order whose answer is lost is not given a second time.
//!
//! What they share with whoever calculates with covers is the plain logic of
//! this crate, which has no network code: [`DeviceClass`], [`Position`], and the
//! model of one cover with its rules and its sentences ([`Cover`],
//! [`status_sentence`]). The model decides where a cover is by itself; the
//! adapters do not use it, because in a home only the device knows that.
//!
//! # Example
//!
//! ```
//! use cave_home_cover::{Cover, CoverCommand, CoverState, DeviceClass, Lang, Position};
//!
//! // A motorised venetian blind: positions and tilts.
//! let mut blind = Cover::with_class_defaults(DeviceClass::Blind);
//!
//! // Drive it half open, then tilt the slats — tilt does not move the blind.
//! blind.apply(CoverCommand::SetPosition(Position::new(50).unwrap())).unwrap();
//! blind.apply(CoverCommand::SetTiltPosition(Position::new(20).unwrap())).unwrap();
//! assert_eq!(blind.position(), Position::new(50).unwrap());
//! assert_eq!(blind.state(), CoverState::Stopped);
//!
//! // The household sees plain language, never a percentage.
//! let said = cave_home_cover::status_sentence(
//!     blind.class(), blind.state(), blind.position(), Lang::En,
//! );
//! assert_eq!(said, "The blinds is half open.");
//! ```

pub mod device_class;
pub mod garage;
mod http;
pub mod label;
pub mod machine;
pub mod position;
mod shown;
pub mod somfy;
pub mod state;

/// Where the sentences of the adapters are in the log.
const LOG: &str = "cave_home_cover";

pub use device_class::{DeviceClass, Features};
pub use label::{Lang, status_sentence};
pub use machine::{CommandError, Cover, CoverCommand};
pub use position::{Position, PositionError};
pub use state::CoverState;
