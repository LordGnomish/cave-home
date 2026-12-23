// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! `cave-home-esphome` — `ESPHome` devices in the home (ADR-032).
//!
//! `ESPHome` is the most popular way to put a custom ESP32/ESP8266 sensor or
//! switch on a home network. cave-home talks to those devices the same way Home
//! Assistant does: over their **native API**, small messages on TCP port 6053,
//! plain or encrypted.
//!
//! - [`adapter`] — connects to the devices, shows them in the home and tells
//!   them what the home wants. This is what a program needs. It is behind the
//!   feature `home`, which is on by default; without it the crate has nothing
//!   to do with the home and opens no connection.
//! - [`messages`] — what a device and a hub say to each other.
//! - [`frame`], [`varint`] — how a plain message is put on the wire.
//! - [`message`], [`entity`], [`hash`], [`label`] — the names of the first 29
//!   messages, and a small model of entities with words for a household.
//!
//! What is said, and when, is as in `aioesphomeapi` 44.24.1 (MIT), the client
//! library of the protocol. The firmware of the devices (GPL-3.0) was **not**
//! read: cave-home is the hub and only has to speak to them. What is here and
//! what is not is in `parity.manifest.toml`.
//!
//! # Example
//!
//! ```
//! use cave_home_esphome::frame::{ApiFrame, FrameDecode};
//!
//! // A PingRequest (message type 7) with an empty body, framed for the wire.
//! let bytes = ApiFrame::new(7, Vec::new()).encode();
//! assert_eq!(bytes, [0x00, 0x00, 0x07]); // preamble, length 0, type 7
//!
//! // It decodes back, reporting how many bytes it consumed.
//! let FrameDecode::Frame { frame, consumed } = ApiFrame::decode(&bytes)? else {
//!     panic!("a whole frame is present");
//! };
//! assert_eq!(frame.message_type, 7);
//! assert_eq!(consumed, bytes.len());
//! # Ok::<(), cave_home_esphome::EsphomeError>(())
//! ```

// What is cast fits: the length and the number of a message into a `u32`, and
// what a person sets into the numbers that a device has room for.
#![allow(clippy::cast_possible_truncation)]

#[cfg(feature = "home")]
pub mod adapter;
pub mod entity;
pub mod error;
pub mod frame;
pub mod hash;
pub mod label;
pub mod message;
pub mod messages;
pub mod varint;

pub use entity::{EntityCategory, EntityInfo, EntityKind};
pub use error::{EsphomeError, Result};
pub use frame::{ApiFrame, FrameDecode};
pub use hash::fnv1_hash;
pub use label::Lang;
pub use message::MessageType;
