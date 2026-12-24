// SPDX-License-Identifier: Apache-2.0
//! The copies that the home makes of itself every night
//! ([`cave_home_backup::Nightly`], docs/backup.md).
//!
//! They are in every home, and there is no section for them: `cave-home backup`
//! says where they go, also while the home runs. As long as nobody has said that
//! the home makes none, and says so when it has gone without one for a night.

use super::{Adapter, NotNow, With};
use crate::Component;
use crate::configuration::{HomeSettings, Reading};
use crate::copies;
use crate::log::log_line;
use crate::orders::Taking;
use cave_home_backup::Nightly;

pub struct Copies;

/// The part that makes them.
pub struct EveryNight {
    nightly: Nightly,
    /// The command asks something ([`copies::answer`]).
    _orders: Taking,
}

impl Adapter for Copies {
    const NAME: &'static str = "the copies of your home";
    const COMPONENT: Component = Component::Core;
    /// What the home is called.
    type Settings = String;
    type Running = EveryNight;

    fn read(_: &mut Reading, home: &HomeSettings) -> Option<String> {
        Some(copies::name_of(home))
    }

    async fn start(name: &String, with: &With) -> Result<EveryNight, NotNow> {
        let backup = copies::backup_of(&with.folder, name);
        let nightly = Nightly::start(&with.home, backup.clone(), with.copies);
        let nightly = nightly.map_err(|refused| NotNow::Never(refused.to_string()))?;
        let asked = backup.clone();
        let orders = with.orders.take_for(copies::ORDERS, move |words, _| {
            copies::answer(asked.clone(), words)
        });
        match tokio::task::spawn_blocking(move || backup.place()).await {
            Ok(Ok(Some(place))) => log_line(&format!(
                "your home makes a copy of itself every night, in {}",
                place.display()
            )),
            // The home says that itself when it is time.
            Ok(Ok(None)) | Err(_) => {}
            Ok(Err(error)) => log_line(&error.to_string()),
        }
        Ok(EveryNight {
            nightly,
            _orders: orders,
        })
    }

    async fn stop(running: EveryNight) {
        running.nightly.stop().await;
    }
}
