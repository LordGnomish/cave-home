// SPDX-License-Identifier: Apache-2.0
// Portions of aiohue (Apache-2.0): copyright 2018 Paulus Schoutsen
// Copyright 2026 cave-home contributors
// Source: home-assistant-libs/aiohue@v4.8.1 aiohue/v1/__init__.py
//! Philips Hue v1 REST API client. Ports `aiohue.v1` line-by-line.
//!
//! v1 is the legacy `ColdRoom` REST API (JSON over HTTP, application-key in
//! the URL path). Most modern Hue Bridges (v2 / square) also expose v1; we
//! keep this surface to support round-bridge / firmware-frozen units.
//!
//! Modules mirror upstream files: [`api`] (`api.py`), [`lights`]
//! (`lights.py`), [`groups`] (`groups.py`), [`scenes`] (`scenes.py`),
//! [`sensors`] (`sensors.py`), [`config`] (`config.py`).

pub mod api;
pub mod bridge;
pub mod config;
pub mod groups;
pub mod lights;
pub mod scenes;
pub mod sensors;
