// SPDX-License-Identifier: Apache-2.0
//! Devices of the second generation and later, which speak JSON-RPC
//! (<https://shelly-api-docs.shelly.cloud/gen2/>).

pub mod auth;
pub mod known;
pub mod line;
mod target;
pub mod things;

pub use target::Target;
