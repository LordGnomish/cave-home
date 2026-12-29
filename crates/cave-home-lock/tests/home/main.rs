// SPDX-License-Identifier: Apache-2.0
//! Locks of Nuki in the home, end to end: the broker of the home on 127.0.0.1, a
//! home in a folder of its own, the adapter between the two, and a lock and a
//! bridge written for these tests from the documentation of Nuki. `traces` has
//! what real devices have said.
//!
//! No test waits for a fixed time to see that something has happened: it waits
//! until the home shows it or the lock hears it.

mod bridge;
mod bridges;
mod calls;
mod codes;
mod commands;
mod ear;
mod lock;
mod log;
mod openers;
mod rules;
mod showing;
mod support;
mod traces;
mod wire;
