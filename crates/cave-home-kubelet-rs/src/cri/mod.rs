// SPDX-License-Identifier: Apache-2.0
// Portions of Kubernetes (Apache-2.0): copyright 2014-2025 The Kubernetes Authors
//! CRI v1 client trait + in-memory mock.
//!
//! Phase 1 wires the kubelet against an injected `CriClient` trait.
//! `MockCriClient` provides a deterministic in-memory implementation for
//! tests. Real gRPC wiring lives in workspace-level integration code
//! (Phase 1b — recorded in `parity.manifest.toml`).

pub mod client;
pub mod mock;
pub mod types;

/// Real CRI v1 gRPC transport (tonic). Gated behind the `remote-cri` feature.
#[cfg(feature = "remote-cri")]
pub mod remote;

pub use client::{CriClient, CriError, CriResult};
pub use mock::MockCriClient;
