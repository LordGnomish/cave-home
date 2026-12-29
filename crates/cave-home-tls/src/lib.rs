// SPDX-License-Identifier: Apache-2.0
//! cave-home-tls — the encrypted connections of a home.
//!
//! The page of a home and the port for its devices show the same certificate
//! (docs/adr/ADR-037). [`Certificates`] decides which one that is:
//!
//! 1. the one that the household brings, two PEM [`Files`], for as long as it can
//!    be used;
//! 2. the one from before, when what stands in the files now is no good and that
//!    one has not ended;
//! 3. the one that the home has made for itself, signed by an [`Authority`] of its
//!    own, which a family can install on its phones.
//!
//! So there is always one, and a mistake in a file never leads back to a
//! connection that others can read. [`Certificates::look`] is to be called now and
//! then: it takes a certificate that was renewed without a restart, and makes the
//! own one anew when the home has another address or its end is near. Connections
//! that are open go on as they are.
//!
//! What the home makes is in the folder [`FOLDER`] of its data folder, for its
//! owner only. `authority.key` is the one file nobody else may ever have, and the
//! one without which every phone would have to be set up again.
//!
//! [`provider`] is the only place that says which cryptography is used.

mod authority;
mod certificates;
mod constraints;
mod files;
mod name;
mod network;
mod own;
mod pair;
mod trouble;

pub use authority::Authority;
pub use cave_home_tls_provider::provider;
pub use certificates::{Certificates, PATIENCE};
pub use files::FOLDER;
pub use name::{Name, NoName};
pub use network::Network;
pub use pair::{Files, Pair};
pub use trouble::Trouble;

use ring::digest::{SHA256, digest};

/// The SHA-256 of a certificate, as phones and computers show it: pairs of
/// digits with colons between them.
#[must_use]
pub fn fingerprint(certificate: &[u8]) -> String {
    let digest = digest(&SHA256, certificate);
    let pairs = digest.as_ref().iter().map(|byte| format!("{byte:02X}"));
    pairs.collect::<Vec<_>>().join(":")
}
