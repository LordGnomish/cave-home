// SPDX-License-Identifier: Apache-2.0
//! Devices of the first generation, which answer over HTTP and tell of changes
//! in messages of their own (<https://shelly-api-docs.shelly.cloud/gen1/>).

pub mod coap;
pub mod known;
mod target;
pub mod things;

pub use target::Target;
