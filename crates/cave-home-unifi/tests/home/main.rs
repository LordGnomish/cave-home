// SPDX-License-Identifier: Apache-2.0
//! A `UniFi` console in the home, end to end: a home in a folder of its own,
//! the adapter, and a console on this computer that speaks HTTPS and WebSocket.
//!
//! The family and the house are invented, and the addresses are those for
//! documentation (RFC 7042, RFC 5737). No test waits for a fixed time: it waits
//! until the home shows something or the console is asked for something. That
//! something does not happen is shown by what is sent after it, because the
//! adapter takes messages in their order.

mod access;
mod certificate;
mod choosing;
mod ending;
mod house;
mod log;
mod network;
mod protect;
mod protect_key;
mod removed;
mod rules;
mod support;
mod trouble;

use cave_home_unifi::testing::console;
