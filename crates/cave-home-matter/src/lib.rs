// SPDX-License-Identifier: Apache-2.0
//! Matter for the hub: adding devices to a home, and using them.
//!
//! With the feature `hub`, which is on by default, [`home`] is what a program
//! takes: it adds a device with the code from its box and keeps it in the
//! running home. Everything below it works without the rest of cave-home.
//!
//! # From the top to the bottom
//!
//! - [`home`]: the devices as entities, as Home Assistant has them.
//! - [`commissioner`]: how a device gets into the home. [`attestation`] looks
//!   at who has made it, [`store`] keeps the key of the home and the devices.
//! - [`discovery`] and [`codes`]: which devices are there, and what the code on
//!   the box says ([`setup_payload`]).
//! - [`client`]: read, write, command and subscribe, in the messages of [`im`].
//! - [`handshake`]: a session with a new device ([`pase`], [`spake2p`]) and
//!   with one of the home ([`case`], [`identity`]).
//! - [`link`]: the socket, sessions, and messages that are said again until
//!   they arrive. [`message`] and [`session`] are what they are made of.
//! - [`tlv`], [`cert`], [`x509`], [`der`] and [`crypto`]: values, certificates
//!   and keys. The cryptography itself comes from the crates of `RustCrypto`.
//!
//! # What it does not do
//!
//! A device has to be in the network of the house when it is added: by cable,
//! or because another controller has brought it there and shares it. Bluetooth,
//! handing over Wi-Fi or Thread, groups and updates of devices are missing.
//! `parity.manifest.toml` has the whole list.
//!
//! [`acl`], [`fabric`], [`group_key`], [`ota`], [`clusters`] and [`transport`]
//! are from the first phase of this crate. They keep what they are told in
//! memory and send nothing to any device; nothing of the above uses them.
//!
//! # Where it comes from
//!
//! The behaviour is that of `connectedhomeip`, read together with `rs-matter`
//! and `matter.js` (all Apache-2.0), and tested with the published vectors of
//! the first. `parity.manifest.toml` says in which releases. The structure is
//! our own. `rs-matter` is not
//! a dependency: its releases need a newer Rust than this project, and they are
//! made for the side of the device.
//!
//! # What people read
//!
//! No text for a household has the words of the specification in it (ADR-007):
//! a fabric is the home, a node is a device.

pub mod acl;
pub mod attestation;
pub mod case;
pub mod cert;
pub mod client;
pub mod clusters;
pub mod codes;
pub mod commissioner;
pub mod crypto;
pub mod der;
pub mod discovery;
pub mod error;
pub mod fabric;
pub mod group_key;
pub mod handshake;
#[cfg(feature = "hub")]
pub mod home;
pub mod identity;
pub mod im;
pub mod link;
mod mac;
pub mod message;
mod num;
pub mod ota;
pub mod pase;
pub mod prelude;
pub mod session;
pub mod setup_payload;
pub mod spake2p;
pub mod store;
#[cfg(feature = "testing")]
pub mod testing;
pub mod tlv;
pub mod transport;
pub mod x509;

pub use error::MatterError;
