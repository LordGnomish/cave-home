// SPDX-License-Identifier: Apache-2.0
//! cave-home-matter — Matter 1.3+ stack.
//!
//! Line-by-line port of `src/` from `project-chip/connectedhomeip`
//! v1.3.0.0 (SHA `5bb5c9e23d532cea40476fc0bd1d3008522792ba`). The
//! upstream license is Apache-2.0 → permissive, so line-by-line is
//! the agreed port method per ADR-002.
//!
//! Phase 1 MVP scope (commissioner role):
//! - [`setup_payload`]  — QR code + manual pairing code parser.
//! - [`pase`]           — PASE (Spake2+) session establishment.
//! - [`case`]           — CASE operational session.
//! - [`fabric`]         — `FabricTable` (households).
//! - [`acl`]            — `AccessControl` + Privilege.
//! - [`group_key`]      — `GroupDataProvider` (group keys).
//! - [`ota`]            — OTA-Requestor cluster client.
//! - [`clusters`]       — `OnOff`, `LevelControl`, `ColorControl`, Thermostat,
//!   `DoorLock`, `WindowCovering`, `NetworkCommissioning` clients.
//! - [`transport`]      — UDP + BLE GATT commissioning transports.
//! - [`commissioner`]   — `DeviceCommissioner` (pair / unpair).
//! - [`controller`]     — top-level Controller composition.
//! - [`error`]          — `MatterError`.
//! - [`prelude`]        — re-exports for downstream crates.
//!
//! Out of Phase 1 scope: device-side (accessory) Server, full
//! Interaction Model engine, mDNS browse, DAC chain validation,
//! BDX, ICD — see `parity.manifest.toml` `[[unmapped]]`.
//!
//! # UX vocabulary (Charter §6.3, ADR-007)
//! The user-visible Portal + cavectl surface labels a Matter fabric
//! as **"Hane"** / **"Ev"** (household), never "fabric"; nodes are
//! **"Cihaz"** (device); pairing is **"Eşle"**. The internal types
//! keep the upstream chip vocabulary for line-by-line parity, the
//! translation lives at the UI layer (`cave-home-portal::admin::matter`).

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
pub mod tlv;
pub mod transport;
pub mod x509;

pub use error::MatterError;
