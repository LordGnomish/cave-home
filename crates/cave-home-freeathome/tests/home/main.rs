// SPDX-License-Identifier: Apache-2.0
//! A free@home system in a running home. The access point is one written for
//! the tests ([`point`]): HTTPS and WebSocket on 127.0.0.1 with a certificate
//! made in the test, and an invented house of two floors and thirty devices
//! ([`house`]).

mod address;
mod away;
mod changes;
mod client;
mod commands;
mod covers;
mod ending;
mod house;
mod lights;
mod plan;
mod point;
mod rules;
mod sensors;
mod slider;
mod support;
mod thermostats;
mod trouble;
mod trust;
mod valves;
mod walls;
