// SPDX-License-Identifier: Apache-2.0
// Portions of Kubernetes (Apache-2.0): copyright 2014-2025 The Kubernetes Authors
//! Service + `EndpointSlice` caches.
//! Upstream: `pkg/proxy/serviceconfig.go` + `pkg/proxy/endpointslicecache.go`.

pub mod endpointslice_cache;
pub mod service_cache;
pub mod source;
