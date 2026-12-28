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
//! What Home Assistant has, with the same unique ids: the MAC address of the
//! strip, `00005e005301` say, and what stands in the table.
//!
//! | entity | behind the MAC address | when |
//! |---|---|---|
//! | `light`, a part of the strip | `_0`, `_1` … | always |
//! | `light`, the whole strip | nothing | it has several parts |
//! | `select`, the palette of a part | `_palette_0` … | the strip has palettes |
//! | `number`, how fast the effect of a part is, from 0 to 255 | `_speed_0` … | always |
//! | `number`, how much there is of it, from 0 to 255 | `_intensity_0` … | always |
//! | `select`, the saved looks | `_preset` | there are some |
//! | `select`, the lists of looks | `_playlist` | there are some |
//! | `switch`, the night light | `_nightlight` | always |
//!
//! They are called like the strip, with the name of the part behind it. A strip
//! with one part is one light, and its brightness is that of the part and the
//! strip together. The light for the whole strip has the ids of the others in its
//! `group_entities`. A part, a preset or a playlist that is gone is not available
//! and keeps its name and its room: many households have looks that divide the
//! strip in another way. What somebody removes from the home stays away until
//! the adapter starts again.
//!
//! A light says what it can show: colors, white, a white from warm to cold, or
//! several of them. With several it shows a white from warm to cold while all of
//! its white is on and nothing else; whatever else it shows is a color. Where its
//! lamps have a warm and a cold white of their own, the color has both of them
//! (`rgbww_color`).
//!
//! The night light belongs to no device, and so it is in no room until somebody
//! places it: whoever switches on everything in a room does not want its light to
//! fade away. How long it takes and how bright it is at the end is in its
//! attributes, and is set in the app.
//!
//! # Services
//!
//! They are those of the home. `light.turn_on` takes a brightness, a color in any
//! form, an effect and a transition, `select.select_option` a palette or a saved
//! look, `number.set_value` a speed or an intensity. A palette, a speed or an
//! intensity does not switch the light on.
//!
//! As long as the adapter runs there is also `wled.effect`, for the lights of
//! parts, with one or more of `effect`, `palette`, `speed` and `intensity`: the
//! strip hears all of it in one message.
//!
//! # States and commands
//!
//! Only the strip says how it is: over its WebSocket, in its answer to a
//! command, and where it has no WebSocket whenever it is asked, once a second.
//! A command goes out when the one before has been answered, and before anything
//! the home wants to know. Of those that wait the ones that a later one covers
//! are left out, and whoever wanted them hears what became of the later one; a
//! saved look is never left out. A command that is lost on the way, or for which
//! the strip has no time, goes out again twice; a saved look does not if the
//! strip may have heard it. One that a strip did not take is an error of the
//! service call.
//!
//! The effects, the palettes and what is saved on a strip are asked for once, and
//! again when it says that they have changed or when it has started again. One that
//! has colors, white, and a white from warm to cold is asked as well how its lamps
//! are connected.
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
use cave_home_hub::service::ServiceHandle;
use cave_home_hub::{Home, Refused};
use device::Device;
use orders::Way;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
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
    /// Before a command that was lost on the way goes out once more, and before
    /// it does for the last time. All of it is within the time for the answer.
    pub again: [Duration; 2],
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
            again: [Duration::from_millis(100), Duration::from_millis(300)],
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
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotStarted {
    /// It was not called on a tokio runtime.
    #[error("there is nothing the light strips could run on")]
    NoRuntime,
    #[error(transparent)]
    Home(#[from] Refused),
}

/// The strips of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
#[derive(Debug)]
pub struct Wled {
    stop: watch::Sender<()>,
    /// One task for each strip.
    running: Vec<JoinHandle<()>>,
    /// `wled.effect`, which goes with it.
    effect: ServiceHandle,
}

impl Wled {
    /// Look after the strips in `config` and keep `home` up to date until it is
    /// stopped. It does not wait for them: a strip without power comes into the
    /// home when it has some.
    ///
    /// It runs on the tokio runtime this is called on. Stop the one before first:
    /// when that stops, it says of all its strips that they are not available.
    ///
    /// # Errors
    /// There is no such runtime, or the home has stopped.
    pub fn start(config: WledConfig, home: &Home) -> Result<Self, NotStarted> {
        let runtime = Handle::try_current().map_err(|_| NotStarted::NoRuntime)?;
        let places = Arc::<Places>::default();
        let effect = services::offer(home, &places)?;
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
            effect,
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
            effect,
        } = self;
        drop(effect);
        // Nobody hears it if all have ended already.
        let _ = stop.send(());
        for strip in running {
            if let Err(error) = strip.await {
                tracing::error!(
                    target: LOG,
                    "a light strip has ended: {error} — start your home again"
                );
            }
        }
    }
}

/// What the strips and the service of the adapter share.
#[derive(Default)]
struct Places {
    /// The way to each entity, by its unique id.
    ways: Mutex<HashMap<String, Way>>,
    /// By which address each strip is in the home, by its MAC address.
    owners: Mutex<HashMap<String, usize>>,
}

impl Places {
    fn add(&self, unique_id: &str, way: Way) {
        self.ways.lock().insert(unique_id.to_owned(), way);
    }

    fn way(&self, unique_id: &str) -> Option<Way> {
        self.ways.lock().get(unique_id).cloned()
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

    #[test]
    fn there_is_time_for_all_tries_of_a_command() {
        let Pace {
            answer,
            again: [one, other],
            ..
        } = Pace::default();
        assert!(one < other && one + other < answer / 2);
    }
}
