// SPDX-License-Identifier: Apache-2.0
//! Tasmota devices in the home, end to end: the real broker on 127.0.0.1, a
//! home in a folder of its own, the adapter between the two, and simulated
//! devices that speak MQTT 3.1.1 over TCP.
//!
//! No test waits for a fixed time: it waits until the home shows something or
//! a device hears something. That something does not happen is shown by what
//! is sent after it, because the adapter takes messages in their order.

mod away;
mod commands;
mod device;
mod ending;
mod lights;
mod limits;
mod log;
mod newer;
mod pairing;
mod places;
mod quiet;
mod removed;
mod rules;
mod shared;
mod states;
mod support;
mod upstream;
mod wire;
