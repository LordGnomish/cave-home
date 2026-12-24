// SPDX-License-Identifier: Apache-2.0
//! `cave-home-zwave` — the commands of Z-Wave.
//!
//! What a device says over the radio is a command: a class, a number and a body.
//! [`command_class`] reads and writes twelve classes the way node-zwave-js
//! 15.34.1 (MIT) does, [`value`] says what such a command means to a home, and
//! [`label`] says it in English, German and Turkish. [`sensor_decode`] has the
//! form in which numbers travel, [`address`] names a device and its parts.
//!
//! [`serial`] speaks to a stick at a serial port or in the network. [`network`]
//! lets devices in and out and speaks to them with their keys, and [`security`]
//! encrypts.
//!
//! What a device can and the entities are not here yet, and no program uses the
//! crate. `parity.manifest.toml` lists what is there and what is missing. Every
//! reader returns a [`error::ZwaveResult`] and never panics.
//!
//! # Example
//!
//! ```
//! use cave_home_zwave::{Command, Lang, describe};
//!
//! // A bedroom switch reports it just turned on (Binary Switch Report, 0xFF).
//! let cmd = Command::decode(&[0x25, 0x03, 0xFF]).expect("valid report");
//! let value = cmd.to_value().expect("switch carries a value");
//! assert_eq!(describe(&value, Some("Bedroom"), Lang::En), "Bedroom switch on");
//!
//! // And it round-trips back to the same bytes.
//! assert_eq!(cmd.encode(), vec![0x25, 0x03, 0xFF]);
//! ```

pub mod address;
pub mod command_class;
pub mod error;
pub mod label;
pub mod network;
pub mod security;
pub mod sensor_decode;
pub mod serial;
pub mod value;
mod wire;

pub use address::{Address, DeviceRole};
pub use command_class::{Command, CommandClass, LevelChange, ThermostatMode};
pub use error::{ZwaveError, ZwaveResult};
pub use label::{Lang, describe};
pub use sensor_decode::FixedPoint;
pub use value::{Quantity, TemperatureUnit, Value};
