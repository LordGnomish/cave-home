// SPDX-License-Identifier: Apache-2.0
//! Devices that are added to a home and used there. The devices are made of
//! the parts of this crate and run on 127.0.0.1 (`cave_home_matter::testing`).
#![cfg(feature = "hub")]

mod away;
mod before;
mod bridge;
mod closures;
mod commands;
mod discovery;
mod ending;
mod joining;
mod kinds;
mod lamps;
mod log;
mod names;
mod network;
mod recorded;
#[path = "../common/relay.rs"]
mod relay;
mod store;
mod support;

use cave_home_matter::testing::{TestError, TestResult, device};
