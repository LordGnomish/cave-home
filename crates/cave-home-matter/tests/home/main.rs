// SPDX-License-Identifier: Apache-2.0
//! Devices that are added to a home and used there. The devices are made of
//! the parts of this crate and run on 127.0.0.1 (`tests/common/device.rs`).
#![cfg(feature = "hub")]

mod away;
mod bridge;
mod commands;
#[path = "../common/device.rs"]
mod device;
mod discovery;
mod ending;
#[path = "../common/factory.rs"]
mod factory;
mod joining;
mod kinds;
mod lamps;
mod log;
mod network;
mod recorded;
#[path = "../common/relay.rs"]
mod relay;
mod store;
mod support;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult<T = ()> = Result<T, TestError>;
