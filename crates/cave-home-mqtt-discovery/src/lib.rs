// SPDX-License-Identifier: Apache-2.0
//! cave-home-mqtt-discovery — devices that introduce themselves.

mod abbreviations;
mod adapter;
mod announcement;
mod classes;
mod colors;
mod control;
mod devices;
mod entity;
mod fields;
mod kinds;
mod moments;
mod notes;
mod routes;
mod template;
mod text;
mod wish;

pub use adapter::{MqttDiscovery, Settings};
pub use devices::{MAX_DEVICES, MAX_ENTITIES, MAX_ENTITIES_OF_A_DEVICE};
pub use wish::{AskError, Color, Flash, LightWish, SERVICES, Wish};
