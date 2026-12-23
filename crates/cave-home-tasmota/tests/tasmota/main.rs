// SPDX-License-Identifier: Apache-2.0
//! What Tasmota devices say and understand, tested through what the crate
//! offers a hub.
//!
//! A message with the name of a page behind it is an example of that page of
//! the public documentation, <https://tasmota.github.io/docs/>, read on
//! 2026-12-23. All others are written for these tests.

mod commands;
mod getting_known;
mod messages;
mod properties;
mod simulated;
mod stories;
mod support;
mod topics;

type TestResult = Result<(), Box<dyn std::error::Error>>;
