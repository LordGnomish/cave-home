// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! `cave-home-knx` — a KNX installation in the home (ADR-011).
//!
//! KNX is the dominant European building-automation bus: a cable in the walls,
//! and an interface to the network in the cabinet. The hub is told the address of
//! the interface, a file in the way of Home Assistant's `knx:` says which group
//! address is what, and lights, blinds, thermostats, sensors and scenes are in the
//! home.
//!
//! - [`home`] — the adapter: [`Knx::start`](home::Knx::start) with a
//!   [`Home`](cave_home_hub::Home). Start here.
//! - [`installation`] — `knx.yaml`: what is in the house, or what a person has to
//!   change in the file, by line.
//! - [`line`](mod@line) — the connection: tunnels over UDP and TCP, routing, and the search
//!   for interfaces.
//!
//! These three are behind the feature `runtime`, which is on by default. Without it
//! the crate is the codec alone and needs nothing but the standard library:
//!
//! - [`address`] — [`GroupAddress`] (3-level / 2-level / free) and
//!   [`IndividualAddress`].
//! - [`dpt`] — the datapoint types: how a value is written in bytes.
//! - [`value`] — what a sensor can measure: the datapoint types by name and number,
//!   with units and classes.
//! - [`apci`] / [`telegram`] — reading, answering and writing the value of a group.
//! - [`cemi`] — how an interface wraps a telegram.
//! - [`knxip`] — the frames of KNXnet/IP.
//! - [`label`] — plain EN / DE / TR descriptions of an action.
//!
//! # Where it comes from
//!
//! The public KNX specification, xknx (MIT) and the integration `knx` of Home
//! Assistant (Apache-2.0); `parity.manifest.toml` lists the files. The source of
//! KNXd (GPL-3.0) was not opened (ADR-002).
//!
//! # What is not here
//!
//! KNX IP Secure and KNX Data Secure: whoever wants a key is told apart and named
//! in the log. Colors and white of lights, fans, weather stations and values the
//! hub tells the bus by itself. Access to the bus over USB or a serial line, and a
//! server for other KNX programs. The rest is in `parity.manifest.toml`.
//!
//! # Example of the codec
//!
//! ```
//! use cave_home_knx::{
//!     address::{GroupAddress, IndividualAddress},
//!     dpt::dpt9,
//!     label::{Action, Lang},
//!     telegram::{GroupTelegram, Payload},
//! };
//!
//! // The thermostat (1.1.5) tells the living-room heating group (1/2/3) it is 21°C.
//! let source = IndividualAddress::parse("1.1.5")?;
//! let group = GroupAddress::parse("1/2/3")?;
//! let payload = dpt9::encode(21.0)?.to_vec();
//! let telegram = GroupTelegram::write(source, group, payload);
//!
//! // It round-trips through the application data unit unchanged.
//! let apdu = telegram.encode_apdu()?;
//! let decoded = GroupTelegram::decode_apdu(source, group, &apdu)?;
//! if let Payload::Bytes(bytes) = &decoded.payload {
//!     assert!((dpt9::decode(bytes)? - 21.0).abs() < 1e-9);
//! }
//!
//! // And the household sees a plain sentence, never a datapoint type.
//! assert_eq!(Action::Temperature { celsius: 21 }.describe(Lang::En), "Temperature 21°");
//! # Ok::<(), cave_home_knx::KnxError>(())
//! ```

// The DPT codec is, by nature, a wall of deliberate integer/float casts between
// the wire representation and semantic values (the same precision tradeoffs the
// public KNX datapoint tables specify). These pedantic cast lints fire by design.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    clippy::cast_lossless,
    clippy::missing_const_for_fn,
    clippy::similar_names,
    clippy::doc_markdown,
    clippy::too_long_first_doc_paragraph
)]

pub mod address;
pub mod apci;
pub mod cemi;
pub mod dpt;
pub mod error;
#[cfg(feature = "runtime")]
pub mod home;
#[cfg(feature = "runtime")]
pub mod installation;
pub mod knxip;
pub mod label;
#[cfg(feature = "runtime")]
pub mod line;
pub mod telegram;
pub mod value;

pub use address::{GroupAddress, GroupAddressStyle, IndividualAddress};
pub use apci::GroupService;
pub use error::{KnxError, Result};
pub use label::{Action, Lang};
pub use telegram::{GroupTelegram, Payload};

/// The target of everything this crate writes into the log.
#[cfg(feature = "runtime")]
const LOG: &str = "cave_home_knx";
