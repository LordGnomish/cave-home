// SPDX-License-Identifier: Apache-2.0
//! The task that writes down what happens in the running home.
//!
//! ```no_run
//! use cave_home_history::recorder::{Recorder, RecorderSettings};
//! use cave_home_hub::{Home, HomeConfig};
//! use std::path::Path;
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let data_dir = Path::new("/var/lib/cave-home");
//! let home = Home::start(HomeConfig { data_dir: data_dir.into() })?;
//! let recorder = Recorder::start(&home, data_dir, RecorderSettings::default())?;
//! // Whoever shows the home asks the history.
//! let history = recorder.history();
//! let opened = tokio::task::spawn_blocking(move || {
//!     history.last_change("binary_sensor.front_door", Some("on"), i64::MAX)
//! });
//! println!("{:?}", opened.await?);
//! // The recorder first, so that it hears everything.
//! recorder.stop().await?;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```

mod dating;
mod inbox;
mod writer;

#[cfg(test)]
mod tests;

use crate::store::{Description, FOLDER_NAME, History, HistoryError, Settings};
use cave_home_hub::{Event, Home, ListenerHandle};
use inbox::{Inbox, Report};
use serde_json::Value as Json;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime};
use tokio::sync::oneshot;
use writer::Writer;

/// The longest text about an entity that is kept. A state is not longer in
/// Home Assistant either.
const LONGEST: usize = 255;

/// The settings of a recorder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecorderSettings {
    /// What is kept, and for how long.
    pub history: Settings,
    pub leave_out: LeaveOut,
    /// How often what has happened is brought to the disk: a power cut costs
    /// so much at most. It is not written when nothing has happened.
    ///
    /// Each time a page of 4096 bytes is written at least, so this decides
    /// how much is written to an SD card.
    pub save_every: Duration,
    /// How many changes may happen from one time to the next. Of more than
    /// that only the last state of each entity is written down.
    pub queue: usize,
}

impl Default for RecorderSettings {
    /// Every second, with 20,000 changes in it at most.
    fn default() -> Self {
        Self {
            history: Settings::default(),
            leave_out: LeaveOut::default(),
            save_every: Duration::from_secs(1),
            queue: 20_000,
        }
    }
}

/// The entities of which there is to be no history.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeaveOut {
    /// By their ids: `sensor.clock`.
    pub entity_ids: BTreeSet<String>,
    /// By what they are, the part of the id before the point: `camera`.
    pub kinds: BTreeSet<String>,
}

impl LeaveOut {
    fn has(&self, entity_id: &str) -> bool {
        let kind = entity_id.split('.').next().unwrap_or(entity_id);
        self.entity_ids.contains(entity_id) || self.kinds.contains(kind)
    }
}

/// How much a recorder has done since it started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// The states that were written down.
    pub recorded: u64,
    /// Those that were not, because there were too many at once or because
    /// the disk had no room for long. Each was the state for a short time
    /// only, unless the disk was full.
    pub lost: u64,
}

/// Writes down what happens in a home, until it is [stopped](Self::stop).
///
/// One that is dropped stops as well, and nobody hears whether everything
/// was saved.
#[derive(Debug)]
#[must_use = "a recorder that nobody holds stops"]
pub struct Recorder {
    history: Arc<History>,
    folder: PathBuf,
    inbox: Arc<Inbox>,
    numbers: Arc<Numbers>,
    /// Ends the listening when it goes.
    listener: ListenerHandle,
    /// Ends the thread when it goes.
    orders: mpsc::Sender<Stop>,
}

/// Where to say how the last writing went.
type Stop = oneshot::Sender<io::Result<()>>;

/// What the thread has counted.
#[derive(Debug, Default)]
struct Numbers {
    recorded: AtomicU64,
    lost: AtomicU64,
}

impl Recorder {
    /// Open the history in the folder [`FOLDER_NAME`] of `data_dir`, and
    /// write down from now on what happens in `home`. It begins with the
    /// states there are. It reads and writes files before it returns.
    ///
    /// # Errors
    /// The history cannot be used, for a reason that is a sentence for the
    /// person at the hub. The home can go on without.
    pub fn start(
        home: &Home,
        data_dir: &Path,
        settings: RecorderSettings,
    ) -> Result<Self, HistoryError> {
        let history = Arc::new(History::open(data_dir, &settings.history)?);
        let inbox = Arc::new(Inbox::new(settings.queue.max(1)));
        let numbers = Arc::new(Numbers::default());
        let mut writer = Writer::new(history.clone(), inbox.clone(), numbers.clone());
        writer.begin();

        let leave_out = settings.leave_out;
        let listening = (inbox.clone(), leave_out.clone());
        let listener = home.bus().async_listen_dyn(
            "state_changed",
            Arc::new(move |event| {
                let (inbox, leave_out) = &listening;
                if let Some(report) = read(event, leave_out) {
                    inbox.put(report);
                }
            }),
        );
        for state in home.states().all(None) {
            let is_restored = state.attributes.contains_key(ATTR_RESTORED);
            if !is_restored && !leave_out.has(&state.entity_id) {
                inbox.put(Report {
                    steady: steady(),
                    description: described(|name| state.attributes.get(name)),
                    state: Some(state.state.into()),
                    entity_id: state.entity_id.into(),
                });
            }
        }

        let (orders, ordered) = mpsc::channel();
        let every = settings.save_every;
        thread::Builder::new()
            .name("history".to_owned())
            .spawn(move || writer.run(&ordered, every))
            .map_err(HistoryError::NoThread)?;
        Ok(Self {
            history,
            folder: data_dir.join(FOLDER_NAME),
            inbox,
            numbers,
            listener,
            orders,
        })
    }

    /// The history, to ask it something. It can be asked for as long as
    /// somebody holds it, also after the recorder has stopped.
    #[must_use]
    pub fn history(&self) -> Arc<History> {
        self.history.clone()
    }

    #[must_use]
    pub fn counts(&self) -> Counts {
        Counts {
            recorded: self.numbers.recorded.load(Ordering::Relaxed),
            lost: self.numbers.lost.load(Ordering::Relaxed) + self.inbox.lost(),
        }
    }

    /// Write down what has happened up to now, and stop.
    ///
    /// # Errors
    /// [`HistoryError::NotSaved`]: it has stopped, and what happened last is
    /// not on the disk.
    pub async fn stop(self) -> Result<(), HistoryError> {
        drop(self.listener);
        let (sender, saved) = oneshot::channel();
        let ordered = self.orders.send(sender);
        let saved = match (ordered, saved.await) {
            (Ok(()), Ok(saved)) => saved,
            _ => Err(io::Error::other("the history had ended before")),
        };
        saved.map_err(|reason| HistoryError::NotSaved {
            folder: self.folder,
            reason,
        })
    }
}

/// The attribute of an entity that the home knows from before and that has
/// not been added since the start: its state says nothing.
const ATTR_RESTORED: &str = "restored";

/// What a `state_changed` says, `None` if it is of no interest.
fn read(event: &Event, leave_out: &LeaveOut) -> Option<Report> {
    let entity_id = event.data.get("entity_id")?.as_str()?;
    if leave_out.has(entity_id) {
        return None;
    }
    let new = event.data.get("new_state").filter(|new| !new.is_null());
    let attribute = |name: &str| new?.get("attributes")?.get(name);
    if attribute(ATTR_RESTORED).is_some() {
        return None;
    }
    let state = match new {
        Some(new) => Some(new.get("state")?.as_str()?.into()),
        None => None,
    };
    Some(Report {
        entity_id: entity_id.into(),
        steady: steady(),
        state,
        description: described(attribute),
    })
}

/// What the attributes say about an entity.
fn described<'a>(attribute: impl Fn(&'static str) -> Option<&'a Json>) -> Arc<Description> {
    let text = |name| {
        let text = attribute(name)?.as_str()?;
        let end = text.char_indices().map(|(at, _)| at).nth(LONGEST);
        Some(Arc::from(&text[..end.unwrap_or(text.len())]))
    };
    Arc::new(Description {
        name: text("friendly_name"),
        unit: text("unit_of_measurement"),
        device_class: text("device_class"),
        state_class: text("state_class"),
    })
}

/// Milliseconds on a clock that nobody sets, and that goes on while the
/// computer sleeps.
fn steady() -> i64 {
    use rustix::time::{ClockId, clock_gettime};
    #[cfg(target_os = "linux")]
    let clock = ClockId::Boottime;
    #[cfg(not(target_os = "linux"))]
    let clock = ClockId::Monotonic;
    let now = clock_gettime(clock);
    now.tv_sec * 1_000 + now.tv_nsec / 1_000_000
}

/// Milliseconds since 1970 on the clock of the computer, 0 for a time before
/// that.
fn wall() -> i64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(0))
}
