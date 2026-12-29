// SPDX-License-Identifier: Apache-2.0
//! Devices that introduce themselves, end to end: the real broker, a home in a
//! folder of its own and the adapter between the two, in one process.
//!
//! What a device is and shows is compared with Home Assistant in the crate
//! itself (`src/devices/tests.rs`). Here it is about the way there and back,
//! about what goes and comes back, and about how much there is room for.
//!
//! No test waits for a fixed time: it waits until the home shows something or
//! a device hears something. That something does not happen is shown by what
//! is sent after it, because the adapter takes messages in their order.

mod coming_and_going;
mod commands;
mod ear;
mod ending;
mod limits;
mod log;
mod lost;
mod native;
mod origin;
mod restart;
mod rules;
mod showing;
mod support;
mod time;
