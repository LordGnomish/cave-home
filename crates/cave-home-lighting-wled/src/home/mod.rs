// SPDX-License-Identifier: Apache-2.0
//! Strips in the running home (ADR-035).
//!
//! ```no_run
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_lighting_wled::home::{Wled, WledConfig};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let config = WledConfig {
//!     devices: vec!["192.0.2.10".parse()?, "kitchen.example.net".parse()?],
//!     ..WledConfig::default()
//! };
//! let strips = Wled::start(config, &home)?;
//! // … the strips are in `home.states()` a moment later.
//! strips.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What the home gets
//!
//! | entity | unique id | when |
//! |---|---|---|
//! | `light`, a part of the strip | MAC address `_` number: `00005e005301_0` | always |
//! | `light`, the whole strip | the MAC address | it has several parts |
//! | `select`, the saved looks | MAC address `_preset` | there are some |
//! | `select`, the lists of looks | MAC address `_playlist` | there are some |
//!
//! They are called like the strip, with the name of the part behind it. A strip
//! with one part is one light, and its brightness is that of the part and the
//! strip together. A part, a preset or a playlist that is gone is not available
//! and keeps its name and its room: many households have looks that divide the
//! strip in another way.
//!
//! A light has the attributes of Home Assistant (`supported_color_modes`,
//! `color_mode`, `brightness`, `rgb_color`, `rgbw_color`, `color_temp_kelvin`
//! with its limits, `effect`, `effect_list`), and `palette`, `palette_list`,
//! `speed` and `intensity`, for which Home Assistant has entities. A choice has
//! `options`.
//!
//! # Services
//!
//! `light.turn_on`, `light.turn_off` and `light.toggle` of the home work with
//! brightness. For the rest there are these, for as long as the adapter runs:
//!
//! | service | takes, next to `entity_id` |
//! |---|---|
//! | `wled.turn_on` | `brightness` or `brightness_pct`; `rgb_color`, `rgbw_color` or `color_temp_kelvin`; `effect`, `palette`, `speed`, `intensity`; `transition` in seconds |
//! | `wled.turn_off` | `transition` |
//! | `wled.select_option` | `option` |
//!
//! # States and commands
//!
//! Only the strip says how it is: over its WebSocket, in its answer to a
//! command, and where it has no WebSocket whenever it is asked, once a second.
//! A command goes out when the one before has been answered. Of those that wait
//! the ones that a later one covers are left out, and whoever wanted them hears
//! what became of the later one. A command that a strip did not take is an
//! error of the service call.
//!
//! A strip that does not answer twice is not available, and is asked again
//! after pauses that grow.

mod address;
mod colors;
mod device;
mod entities;
mod orders;
mod services;
mod way;

pub use address::{Address, NoAddress};

use crate::Lang;
use cave_home_hub::Home;
use device::Device;
use orders::Way;
use parking_lot::Mutex;
use services::Services;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

/// Where the log lines of the adapter come from.
const LOG: &str = "cave_home_lighting_wled";

/// How many wishes wait while a strip is busy, before they are sorted.
const WAITING_WISHES: usize = 16;

/// The settings of the adapter.
#[derive(Debug, Clone, Default)]
pub struct WledConfig {
    /// Where the strips are. One that is named twice counts once.
    pub devices: Vec<Address>,
    /// The language of the names an entity gets behind that of its strip.
    pub language: Lang,
    pub pace: Pace,
}

/// How long the adapter waits for what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// For an answer; three times as long for the file with the presets.
    pub answer: Duration,
    /// Until a strip that tells of changes by itself and says nothing is asked
    /// whether it is still there.
    pub heartbeat: Duration,
    /// From one question to the next for a strip that does not tell of changes
    /// by itself.
    pub poll: Duration,
    /// Before the second try. Each pause is twice as long as the one before.
    pub first_pause: Duration,
    /// No pause is longer.
    pub longest_pause: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(5),
            heartbeat: Duration::from_secs(10),
            poll: Duration::from_secs(1),
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(30),
        }
    }
}

impl Pace {
    fn next_pause(&self, pause: Duration) -> Duration {
        (pause * 2).min(self.longest_pause)
    }
}

/// Why the adapter has not started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("there is nothing the light strips could run on")]
pub struct NoRuntime;

/// The strips of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
#[derive(Debug)]
pub struct Wled {
    stop: watch::Sender<()>,
    /// One task for each strip.
    running: Vec<JoinHandle<()>>,
    services: Services,
}

impl Wled {
    /// Look after the strips in `config` and keep `home` up to date until it is
    /// stopped. It does not wait for them: a strip without power comes into the
    /// home when it has some.
    ///
    /// It runs on the tokio runtime this is called on.
    ///
    /// # Errors
    /// There is no such runtime.
    pub fn start(config: WledConfig, home: &Home) -> Result<Self, NoRuntime> {
        let runtime = Handle::try_current().map_err(|_| NoRuntime)?;
        let places = Arc::<Places>::default();
        let services = Services::register(home.services().clone(), &places);
        let (stop, stopped) = watch::channel(());
        let mut seen = HashSet::new();
        let addresses = config.devices.into_iter();
        let running = addresses
            .filter(|address| seen.insert(address.clone()))
            .enumerate()
            .map(|(place, address)| {
                let (orders, wishes) = mpsc::channel(WAITING_WISHES);
                let device = Device {
                    address,
                    place,
                    home: home.clone(),
                    language: config.language,
                    pace: config.pace,
                    places: places.clone(),
                    orders,
                };
                runtime.spawn(device.run(wishes, stopped.clone()))
            })
            .collect();
        Ok(Self {
            stop,
            running,
            services,
        })
    }

    /// Stop looking after the strips, and wait until nothing of it runs any
    /// more. They stay in the home and are not available.
    ///
    /// If the home has been stopped before, it has ended by itself or ends now.
    pub async fn stop(self) {
        let Self {
            stop,
            running,
            services,
        } = self;
        drop(services);
        // Nobody hears it if all have ended already.
        let _ = stop.send(());
        for strip in running {
            if let Err(error) = strip.await {
                tracing::error!(target: LOG, "a light strip has ended: {error}");
            }
        }
    }
}

/// What the strips and the services of the adapter share.
#[derive(Default)]
struct Places {
    /// The way to each entity that is available, by its id.
    ways: Mutex<BTreeMap<String, Way>>,
    /// By which address each strip is in the home, by its MAC address.
    owners: Mutex<HashMap<String, usize>>,
}

impl Places {
    fn add(&self, entity_id: &str, way: Way) {
        self.ways.lock().insert(entity_id.to_owned(), way);
    }

    fn remove(&self, entity_id: &str) {
        self.ways.lock().remove(entity_id);
    }

    fn way(&self, entity_id: &str) -> Option<Way> {
        self.ways.lock().get(entity_id).cloned()
    }

    /// Have the strip with this MAC address in the home by the address `place`.
    /// Returns whether it is.
    fn take(&self, mac: &str, place: usize) -> bool {
        *self.owners.lock().entry(mac.to_owned()).or_insert(place) == place
    }

    /// There is no strip at the address `place` any more.
    fn give_up(&self, place: usize) {
        self.owners.lock().retain(|_, owner| *owner != place);
    }
}

#[cfg(test)]
mod tests {
    use super::Pace;

    #[test]
    fn a_pause_is_twice_as_long_as_the_one_before_and_never_too_long() {
        let pace = Pace::default();
        let mut pause = pace.first_pause;
        let mut pauses = Vec::new();
        for _ in 0..7 {
            pauses.push(pause.as_secs());
            pause = pace.next_pause(pause);
        }
        assert_eq!(pauses, [1, 2, 4, 8, 16, 30, 30]);
    }
}
