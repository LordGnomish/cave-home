// SPDX-License-Identifier: Apache-2.0
//! Devices for tests, here and in the program: they are made of the parts of
//! this crate, and no real one is needed. They are in no hub that somebody runs.

pub mod air;
pub mod device;
pub mod factory;

/// Whatever has gone wrong in a test.
pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult<T = ()> = Result<T, TestError>;
