// SPDX-License-Identifier: Apache-2.0
//! `cave-home-binary` — the unified single-binary bootstrap/config/dispatch core.
//!
//! Per Charter §5, every cave-home stack on a node compiles into **one** Rust
//! binary: it is the unit of install, the unit of upgrade, and the unit of
//! rollback. There are no sub-processes, sidecars, or helper daemons — the hub
//! *and* the orchestration layer live in the same process.
//!
//! This crate is the **pure logic** of that binary, the part that decides
//! *what* the process should do before any of it actually happens:
//!
//! - [`config`] — the layered node configuration model
//!   (defaults < config file < environment < command-line flags) with
//!   deterministic, documented precedence and validation.
//! - [`cli`] — hand-rolled argument parsing into a typed [`cli::Command`],
//!   with grandma-friendly help text (Charter §6.3, ADR-007).
//! - [`bootstrap`] — given a validated config, the ordered bring-up plan: which
//!   pillars and the orchestration layer to start, and in what order. Planning
//!   only — nothing is launched here.
//! - [`shutdown`] — the graceful-shutdown plan (the bring-up order, reversed).
//! - [`health`] — aggregation of per-component states into the binary's overall
//!   up / degraded / down readiness verdict.
//! - [`version`] — honest build/version info (version, git sha *iff* the build
//!   environment supplied one, build profile, supported-pillar list).
//!
//! # The runtime half
//!
//! The async runtime, real component launch, and OS signal handling live in
//! [`server`] (with [`supervisor`], [`lifecycle`], [`http`], [`apirest`],
//! [`log`]): `cave-home run` boots the K3s-class control plane, the apiserver
//! HTTP surface, and the reconcile loop in-process and shuts them down
//! gracefully in reverse bring-up order; `server` is the same start, `agent`
//! and `etcd` are the other K3s-style roles. On a hub `household` starts what
//! the household has, in the same process: the message broker for its devices
//! ([`messaging`]), which sign in with the one [`sign_in`] of the home; the home
//! core, `Home` of cave-home-hub; its devices, whichever family they are of;
//! the rules in a file of the household ([`automations`]); and the page of the
//! home, the Portal. The start says where all that is (`network`), and
//! [`names`] what the devices are called in a rule. A command reaches the home
//! that runs through [`orders`]. The other parts of the plan
//! (cameras, voice) are not started at all ([`server::starts`]). That, install /
//! upgrade / rollback mechanics and the config file/env loaders are enumerated
//! in `parity.manifest.toml` `[[unmapped]]`. The planning modules above perform
//! no I/O so the decisions stay fully unit-testable.
//!
//! # Single-binary invariant
//!
//! Every [`Component`] this crate knows about runs **in-process** in the one
//! binary. [`bootstrap::Plan::is_single_binary`] asserts that invariant over a
//! computed plan; there is no concept here of spawning a separate OS process
//! for a pillar.

mod accept;
mod adapters;
pub mod apirest;
pub mod automations;
pub mod bootstrap;
pub mod certificate;
pub mod cli;
pub mod config;
pub mod configuration;
pub mod copies;
mod encryption;
mod energies;
pub mod found;
pub mod health;
mod household;
pub mod http;
mod kept;
pub mod lifecycle;
pub mod log;
pub mod memory;
pub mod messaging;
pub mod names;
mod network;
mod newcomers;
pub mod node;
pub mod options;
pub mod orders;
mod own_port;
mod own_sign_ins;
pub mod pairing;
pub mod phones;
pub mod server;
pub mod shutdown;
pub mod sign_in;
mod signals;
pub mod supervisor;
pub mod system;
pub mod table;
#[cfg(feature = "tls")]
pub mod tls;
pub mod version;

pub use bootstrap::{Plan, PlanError};
pub use cli::{Command, ParseError};
pub use config::{Config, ConfigError, Layer, NodeRole};
pub use health::{ComponentHealth, Health, HealthState};
pub use version::BuildInfo;

/// A first-class cave-home subsystem that runs **in-process** in the single
/// binary (Charter §5). This is the unit the bootstrap/shutdown plans order.
///
/// Modelled as a closed enum on purpose: this pure-logic crate names the
/// component identities rather than depending on every sibling crate, so the
/// planner stays std-only and fully testable. The real wiring that maps a
/// [`Component`] to its owning crate's start function lives in [`server`] /
/// [`supervisor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Component {
    /// The native K3s-class orchestration layer (ADR-004). It hosts every other
    /// in-process pillar, so it comes up first and goes down last.
    Orchestration,
    /// The embedded Mosquitto-class message broker. Pillars publish/subscribe
    /// through it, so it precedes them.
    Broker,
    /// The HA-core port: state machine + event bus + automation engine
    /// (`cave-home-automation`) and the registries (`cave-home-core`), put
    /// together by `cave-home-hub` (ADR-035) — the behavioural heart.
    Core,
    /// Device protocol stacks (`Zigbee` / `Matter` / `Z-Wave` / `ESPHome` / `MQTT`).
    Integrations,
    /// Camera / NVR (Frigate-class) ingest + inference.
    Cameras,
    /// Local voice assistant (STT + TTS + wake word + intent routing).
    Voice,
    /// The built-in Portal dashboard + API the household actually talks to.
    Portal,
}

impl Component {
    /// All components this binary understands, in a stable canonical order.
    pub const ALL: [Self; 7] = [
        Self::Orchestration,
        Self::Broker,
        Self::Core,
        Self::Integrations,
        Self::Cameras,
        Self::Voice,
        Self::Portal,
    ];

    /// The stable lowercase identifier used in config files, flags and plans.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Orchestration => "orchestration",
            Self::Broker => "broker",
            Self::Core => "core",
            Self::Integrations => "integrations",
            Self::Cameras => "cameras",
            Self::Voice => "voice",
            Self::Portal => "portal",
        }
    }

    /// A grandma-friendly, jargon-free label for the household-facing surfaces
    /// (Charter §6.3). No implementation vocabulary (no "broker", "orchestration",
    /// "MQTT") leaks here.
    #[must_use]
    pub const fn friendly_name(self) -> &'static str {
        match self {
            Self::Orchestration => "Home foundation",
            Self::Broker => "Device messaging",
            Self::Core => "Automations and rules",
            Self::Integrations => "Connected devices",
            Self::Cameras => "Cameras",
            Self::Voice => "Voice control",
            Self::Portal => "Home dashboard",
        }
    }

    /// Parse a component from its config/flag [`key`](Self::key).
    #[must_use]
    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_keys_roundtrip() {
        for c in Component::ALL {
            assert_eq!(Component::from_key(c.key()), Some(c));
        }
    }

    #[test]
    fn unknown_component_key_is_none() {
        assert_eq!(Component::from_key("nope"), None);
        assert_eq!(Component::from_key(""), None);
    }

    #[test]
    fn component_keys_are_unique() {
        let mut keys: Vec<&str> = Component::ALL.iter().map(|c| c.key()).collect();
        keys.sort_unstable();
        let before = keys.len();
        keys.dedup();
        assert_eq!(before, keys.len(), "component keys must be unique");
    }

    #[test]
    fn friendly_names_carry_no_implementation_jargon() {
        // Charter §6.3 / ADR-007: household-facing labels stay in home vocabulary.
        let banned = [
            "pod",
            "kubelet",
            "etcd",
            "namespace",
            "rbac",
            "mqtt",
            "broker",
            "orchestration",
            "k3s",
            "container",
            "zigbee",
            "modbus",
        ];
        for c in Component::ALL {
            let lower = c.friendly_name().to_ascii_lowercase();
            for b in banned {
                assert!(
                    !lower.contains(b),
                    "component {c:?} friendly_name leaks jargon: {b}"
                );
            }
        }
    }
}
