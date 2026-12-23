// SPDX-License-Identifier: Apache-2.0
//! Devices that are added to a home and used there. The devices are made of
//! the parts of this crate and run on 127.0.0.1 (`tests/common/device.rs`).

#[path = "../common/device.rs"]
mod device;
mod discovery;
#[path = "../common/factory.rs"]
mod factory;
mod joining;
mod store;
mod support;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult<T = ()> = Result<T, TestError>;
