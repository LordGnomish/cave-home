// SPDX-License-Identifier: Apache-2.0
//! Which phones there are, for a person who chooses whom the home is to follow.
//!
//! A home does not look for that by itself: it knows nobody but those whom the
//! settings name.

use super::console::{Gate, Station};
use super::memory::Memory;
use super::network::NetworkWire;
use super::report::{Application, Report};
use super::{Device, UnifiConfig};
use crate::console::Console;
use std::sync::Arc;

/// What is on the Wi-Fi of the console of `config` at this moment, by name and
/// without the guests. The console is asked once, and nothing of its answer is kept.
///
/// It has to be the console that the home knows. If the home knows none yet, it is
/// this one from now on, as at the first start.
///
/// # Errors
/// What is the matter and what to do about it, for the person who has asked.
pub async fn on_the_wifi(config: UnifiConfig) -> Result<Vec<Device>, String> {
    let console = Console::at(&config.address, config.kind).map_err(|error| error.to_string())?;
    let memory = Memory::open(&config.data_dir).map_err(|error| error.to_string())?;
    let gate = Gate::new(console.place(), config.certificate, Arc::new(memory));
    let gate = gate.map_err(|error| error.to_string())?;
    let network = Application::Network {
        follows_somebody: true,
    };
    let certificate = gate.certificate.clone();
    let report = Report::new(network, config.address, certificate, gate.file());
    let station = Station::new(console, config.sign_in, gate).map_err(|error| error.to_string())?;
    let settings = config.network.unwrap_or_default();
    let wire = NetworkWire::new(Arc::new(station), &settings);
    let mut devices = match wire.on_the_wifi().await {
        Ok(devices) => devices,
        Err(error) => return Err(report.answer(&error)),
    };
    wire.station.gate.is_open();
    // The program may end after this.
    let _ = wire.station.gate.kept().await;
    devices.sort_by_key(|device| (device.name.to_lowercase(), device.address));
    Ok(devices)
}
