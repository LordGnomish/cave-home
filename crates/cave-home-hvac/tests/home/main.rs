// SPDX-License-Identifier: Apache-2.0
//! Heat pumps in the home, end to end: a home in a folder of its own, the real
//! broker with a bridge that speaks MQTT over TCP, and a maker with a server of
//! its own, all on 127.0.0.1.
//!
//! No test waits for a fixed time: it waits until the home shows something or
//! the heat pump has been told something.

mod bridge;
mod bridge_trouble;
mod extra_heat;
mod log;
mod maker;
mod other_bridges;
mod portal;
mod recorded;
mod rules;
mod support;
mod vitocal;
mod wire;
