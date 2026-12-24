// SPDX-License-Identifier: Apache-2.0
//! Shelly devices in a running home, each of them written for these tests: it
//! speaks HTTP, WebSocket and CoAP on 127.0.0.1 and says what the
//! documentation says such a device says, with data of our own.

mod classic;
mod modern;
mod support;

mod asked;
mod blinds;
mod guests;
mod kinds;
mod lights;
mod log;
mod meters;
mod older;
mod recorded;
mod relays;
mod rules;
mod sensors;
mod sleepers;
mod trouble;
mod values;
