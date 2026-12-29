// SPDX-License-Identifier: Apache-2.0
//! The acceptance test of milestone M1 (ROADMAP.md): "a fresh box boots, a
//! Tasmota lamp pairs over MQTT, the Portal shows it, and an automation can
//! toggle it from a state-change event".
//!
//! `cave-home run` runs here as a process, as a person starts it, and everybody
//! talks to it over real sockets of this computer. Simulated are the devices, a
//! lamp and a switch at the wall ([`tasmota`]), and the browser on somebody's
//! phone ([`browser`]). They get to know what a person gets to know, and from
//! the same places: the lines the program prints and the files it names.
//!
//! The home of [`stop`] runs in the process of the test, which looks inside.
//!
//! No real device has been connected yet.
//!
//! What came after the milestone and needs the same people is here as well:
//! [`by_hand`], [`chosen`], [`configuration`], and a file for each kind of
//! devices.

#[path = "../address/mod.rs"]
mod address;
mod alarm;
mod announced;
#[path = "../bridge/mod.rs"]
mod bridge;
mod browser;
mod by_hand;
mod chosen;
mod configuration;
mod criterion;
mod esphome;
mod helpers;
mod light_strip;
mod log;
mod matter;
mod new_devices;
mod own_sign_in;
#[path = "../ports/mod.rs"]
mod ports;
mod program;
mod robots;
#[path = "../scratch/mod.rs"]
mod scratch;
mod stop;
mod support;
mod tasmota;
mod unifi;
mod wire;
mod zigbee;
