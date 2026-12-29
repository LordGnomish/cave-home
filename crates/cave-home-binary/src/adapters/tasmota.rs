// SPDX-License-Identifier: Apache-2.0
//! Devices with Tasmota. They need no section: whatever signs in to the home and
//! speaks like one is a part of it.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading};

pub struct Tasmota;

impl Adapter for Tasmota {
    const NAME: &'static str = "your devices with Tasmota";
    type Settings = ();
    type Running = cave_home_devices::tasmota::Tasmota;

    fn read(_: &mut Reading, _: &HomeSettings) -> Option<()> {
        Some(())
    }

    async fn start((): &(), with: &With) -> Result<Self::Running, NotNow> {
        let Some(devices) = &with.devices else {
            return Err(NotNow::Never(
                "this part of your home has no port for devices".to_owned(),
            ));
        };
        let later = |why: String| NotNow::Later(Some(why));
        let client = devices.client("tasmota").await;
        let client = client.map_err(|error| later(error.to_string()))?;
        let owners = devices.clone();
        let can_have = move |called: &str, address: &str, is_elsewhere| {
            owners.can_have(called, address, is_elsewhere)
        };
        let running = Self::Running::start_with(client, with.home.clone(), can_have).await;
        running.map_err(|error| later(error.to_string()))
    }

    async fn stop(running: Self::Running) {
        running.stop().await;
    }
}
