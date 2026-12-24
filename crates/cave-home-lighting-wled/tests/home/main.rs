// SPDX-License-Identifier: Apache-2.0
//! Light strips in the home, end to end: a home in a folder of its own, the
//! adapter, and simulated strips that speak HTTP and WebSocket on 127.0.0.1.
//!
//! No test waits for a fixed time to see that something has happened: it waits
//! until the home shows it or a strip hears it.

mod appearing;
mod changes;
mod commands;
mod ending;
mod log;
mod recorded;
mod rules;
mod services;
mod strip;
mod support;
mod trouble;
