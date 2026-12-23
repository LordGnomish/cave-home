// SPDX-License-Identifier: Apache-2.0
//! A KNX installation and the hub, end to end: an interface on 127.0.0.1 that
//! keeps to the rules of KNXnet/IP over UDP and TCP, with devices behind it.
//!
//! No test waits for a fixed time: it waits until something is heard or the
//! home shows something. That something does not happen is shown by what
//! happens after it.

mod colors;
mod covers;
mod devices;
mod hub;
mod interface;
mod line;
mod log;
mod rules;
mod services;
mod support;
mod thermostats;
mod trouble;
