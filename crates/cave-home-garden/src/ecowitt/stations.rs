// SPDX-License-Identifier: Apache-2.0
//! The stations of a home while it runs.

use super::message::{self, Heard, Station};
use super::shown::Shown;
use super::{LOG, PLATFORM};
use crate::Lang;
use cave_home_hub::{Home, Refused};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

/// How long nothing is heard of a sensor until it is not available: a little longer
/// than the longest pause that can be set in a gateway (`UNAVAILABLE_TIMEOUT`,
/// `components/ecowitt/entity.py`).
pub const SILENT_AFTER: Duration = Duration::from_secs(11 * 60);

/// How long nothing is heard of a station until it gives its place to a new one that
/// needs it. A power cut, or a weekend with an empty battery, is shorter.
pub const GONE_AFTER: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// The most stations a home has, those included that it knows from before. A household
/// has one, or one and a gateway in the garage.
pub const MOST_STATIONS: usize = 8;

/// How a home listens to its stations.
#[derive(Debug, Clone)]
pub struct StationsConfig {
    /// What the household calls its station. Without that it has the name of its model.
    pub name: Option<String>,
    pub language: Lang,
    /// See [`SILENT_AFTER`].
    pub silent_after: Duration,
    /// See [`GONE_AFTER`].
    pub gone_after: Duration,
}

impl Default for StationsConfig {
    fn default() -> Self {
        Self {
            name: None,
            language: Lang::En,
            silent_after: SILENT_AFTER,
            gone_after: GONE_AFTER,
        }
    }
}

/// The weather stations of a home that runs. It is to be [stopped](Self::stop).
pub struct Stations {
    shared: Arc<Shared>,
    /// Looks whether one of them is silent.
    watching: JoinHandle<()>,
}

/// A station that the home has.
struct Known {
    shown: Shown,
    /// When it has said something last, or since when the home listens.
    last: Instant,
}

/// Takes what the stations send, wherever that arrives.
#[derive(Clone)]
pub struct Listener(Arc<Shared>);

struct Shared {
    home: Home,
    config: StationsConfig,
    /// By their keys. `None` when nobody listens any more.
    stations: Mutex<Option<BTreeMap<String, Known>>>,
    /// Something is available that was not.
    news: Notify,
}

impl Stations {
    /// Have what stations say in `home` from now on.
    ///
    /// # Panics
    /// Outside a runtime of tokio.
    #[must_use = "stations that nobody holds are not heard"]
    pub fn start(config: StationsConfig, home: &Home) -> Self {
        let known = home.own_entities(PLATFORM).into_iter();
        let known = known.filter_map(|one| Some(one.unique_id().split_once('-')?.0.to_owned()));
        let shared = Arc::new(Shared {
            home: home.clone(),
            config,
            stations: Mutex::new(Some(known.map(|key| (key, Known::new())).collect())),
            news: Notify::new(),
        });
        Self {
            watching: tokio::spawn(watch(shared.clone())),
            shared,
        }
    }

    /// Who takes what they send. There can be several.
    #[must_use]
    pub fn listener(&self) -> Listener {
        Listener(self.shared.clone())
    }

    /// Hear nothing any more. What the stations have said is not available then.
    pub async fn stop(mut self) {
        self.watching.abort();
        let _ = (&mut self.watching).await;
        let stations = self.shared.stations.lock().take();
        for mut known in stations.into_iter().flat_map(BTreeMap::into_values) {
            // A home that has stopped already shows nothing.
            let _ = known.shown.hide();
        }
    }
}

/// Without a [stop](Stations::stop) what they have said stays as it is, and nobody
/// looks after it any more.
impl Drop for Stations {
    fn drop(&mut self) {
        self.watching.abort();
    }
}

impl Listener {
    /// A message has come, a form with these `fields`.
    ///
    /// What of it cannot be read is unknown, and the rest counts. Nothing of the message
    /// goes to the log.
    #[must_use]
    pub fn hear(&self, fields: &[(String, String)]) -> Heard {
        let Some(station) = Station::of(fields) else {
            return Heard::NoStation;
        };
        let readings = message::readings(fields);
        let Shared { home, config, .. } = &*self.0;
        let name = config.name.as_deref().unwrap_or(&station.model);
        let mut there = self.0.stations.lock();
        let Some(stations) = &mut *there else {
            return Heard::Stopped;
        };
        let is_new = !stations.contains_key(&station.key);
        if is_new && stations.len() >= MOST_STATIONS && !self.0.make_room(stations) {
            return Heard::TooMany;
        }
        let known = stations
            .entry(station.key.clone())
            .or_insert_with(Known::new);
        known.last = Instant::now();
        let done = known
            .shown
            .show(home, &station, name, config.language, readings, known.last);
        drop(there);
        self.0.news.notify_one();
        if done.is_ok() {
            Heard::Taken
        } else {
            Heard::Stopped
        }
    }
}

impl Known {
    fn new() -> Self {
        Self {
            shown: Shown::default(),
            last: Instant::now(),
        }
    }
}

impl Shared {
    /// Take the one of `stations` out of the home that has been silent for longest, if
    /// that is long enough. The home remembers its names, should it come back.
    fn make_room(&self, stations: &mut BTreeMap<String, Known>) -> bool {
        let oldest = stations.iter().min_by_key(|(_, known)| known.last);
        let is_gone = |known: &Known| known.last.elapsed() >= self.config.gone_after;
        let gone = oldest.filter(|(_, known)| is_gone(known));
        let Some(key) = gone.map(|(key, _)| key.clone()) else {
            return false;
        };
        let start = format!("{key}-");
        for entity in self.home.own_entities(PLATFORM) {
            if entity.unique_id().starts_with(&start) {
                // Somebody can have removed it already.
                let _ = entity.remove();
            }
        }
        stations.remove(&key);
        true
    }

    /// When the first of all that is available was heard.
    fn first(&self) -> Option<Instant> {
        let stations = self.stations.lock();
        let all = stations.iter().flat_map(BTreeMap::values);
        let first = all.filter_map(|known| known.shown.first()).min();
        drop(stations);
        first
    }
}

/// Hide what nothing is heard of, as long as the home runs.
async fn watch(shared: Arc<Shared>) {
    let so_long = shared.config.silent_after;
    loop {
        let first = shared.first();
        let Some(first) = first else {
            shared.news.notified().await;
            continue;
        };
        // Whatever is heard until then only makes it later.
        sleep_until(first + so_long).await;
        let now = Instant::now();
        let mut stations = shared.stations.lock();
        let hidden = stations
            .iter_mut()
            .flat_map(BTreeMap::values_mut)
            .try_for_each(|known| known.shown.hide_silent(now, so_long));
        drop(stations);
        if hidden == Err(Refused::Stopped) {
            tracing::debug!(target: LOG, "the home has stopped");
            return;
        }
    }
}
