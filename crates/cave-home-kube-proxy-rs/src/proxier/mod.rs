// SPDX-License-Identifier: Apache-2.0
// Portions of Kubernetes (Apache-2.0): copyright 2014-2025 The Kubernetes Authors
//! Proxier composition + reconciler loop.
//! Upstream: `pkg/proxy/iptables/proxier.go` (`syncRunner`).

#[allow(clippy::module_inception)]
pub mod proxier;
pub mod reconciler;
