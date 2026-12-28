// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! `cave-home-freeathome` — a Busch-Jaeger free@home system in the home
//! (ADR-011, ADR-035).
//!
//! [`cave_home_free_home`] knows what free@home means: functions, datapoints,
//! values, the plan of the house. This crate is the way to it. [`FreeAtHome`]
//! signs in to the System Access Point, brings its things into a
//! [`cave_home_hub::Home`] and keeps them as they are in the house.
//!
//! ```text
//!   access point ──HTTPS──▶ client ─▶ everything it knows ─┐
//!        │                                                  ├─▶ things ─▶ home
//!        └────────WebSocket──────────▶ what changes ────────┘
//!        ◀──HTTPS── one command at a time for each thing ◀── services of the home
//! ```
//!
//! # Modules
//! - [`home`] — the adapter: [`FreeAtHome`], its settings and how it is.
//! - [`client`] — requests, answers and the WebSocket.
//! - [`tls`] — the certificate the access point has to have.
//! - [`auth`], [`config`], [`rest`], [`event`], [`model`], [`error`],
//!   [`reconnect`], [`metrics`] — what the client is made of.

#![allow(clippy::module_name_repetitions)]
#![allow(clippy::missing_errors_doc)]
#![allow(clippy::must_use_candidate)]
// Tests lean on expect/unwrap/assert for clarity (workspace convention).
#![cfg_attr(test, allow(clippy::expect_used, clippy::unwrap_used, clippy::panic))]
// This crate's docs are dense with protocol acronyms (SysAP, HTTPS, WSS, mTLS,
// fhapi); backticking every one hurts readability more than it helps.
#![allow(clippy::doc_markdown)]

pub mod auth;
pub mod client;
pub mod config;
pub mod error;
pub mod event;
pub mod home;
pub mod metrics;
pub mod model;
pub mod rest;
pub mod tls;

pub use auth::Credentials;
pub use cave_home_free_home::Lang;
pub use cave_home_tries::pauses as reconnect;
pub use client::{Events, FreeAtHomeClient};
pub use config::{ClientConfig, is_address};
pub use error::{FreeAtHomeError, Result};
pub use event::{DatapointUpdate, FreeAtHomeEvent, parse_datapoint_address, parse_ws_frame};
pub use home::{FreeAtHome, FreeAtHomeConfig, FreeAtHomeStatus, Pace};
pub use metrics::Metrics;
pub use model::DeviceListResponse;
pub use reconnect::Backoff;
pub use rest::{HttpMethod, RestRequest};
pub use tls::{AccessPointCertificate, Fingerprint};
