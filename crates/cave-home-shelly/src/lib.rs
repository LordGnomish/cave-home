// SPDX-License-Identifier: Apache-2.0
//! `cave-home-shelly` — Shelly devices in the home.

mod adapter;
mod address;
mod config;
mod doors;
mod gen1;
mod gen2;
mod keeper;
mod memory;
mod models;
mod net;
mod orders;
mod places;
mod shown;
mod thing;
mod trouble;
mod value;
mod words;

pub use adapter::{DeviceStatus, NoRuntime, Shelly};
pub use address::{Address, NoAddress};
pub use config::{Changes, Pace, Password, ShellyConfig, ShellyDevice};
pub use gen2::things::LEAK as LEAK_SENSOR;
pub use orders::Setting;
pub use trouble::Trouble;
pub use words::Language;

/// Where the log lines of the adapter come from.
const LOG: &str = "cave_home_shelly";
