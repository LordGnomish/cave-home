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

mod attributes;
mod choice;
mod dating;
mod inbox;
mod writer;

#[cfg(test)]
mod tests;

pub use choice::{Choice, is_private};

use crate::store::{Description, FOLDER_NAME, History, HistoryError, Settings, Value};
use cave_home_hub::{Event, Home, ListenerHandle};
use choice::{is_text, wants};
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
    /// The entities of which there is a history, and those of which there is
    /// none. With neither it is all of them. The two decide together as in Home
    /// Assistant: an id that is named here decides before a pattern, and a
    /// pattern before a kind.
    ///
    /// Nothing here has an entity recorded that [is private](is_private), a group
    /// with one in it, or a text (`text`, `input_text`) with the `mode` `password`,
    /// the state of which is the password.
    pub include: Choice,
    pub exclude: Choice,
    /// What an `event` can be of which there is never a history, whatever the two
    /// above say: `access_granted` tells when somebody came home.
    pub private_events: BTreeSet<String>,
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
            include: Choice::default(),
            exclude: Choice::default(),
            private_events: BTreeSet::new(),
            save_every: Duration::from_secs(1),
            queue: 20_000,
        }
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
    orders: mpsc::Sender<Order>,
}

/// Where to say how it went.
type Answer = oneshot::Sender<io::Result<()>>;

/// What the thread is to do besides writing.
#[derive(Debug)]
enum Order {
    Stop(Answer),
    /// Have the history of the first under the second id, or take it out.
    Move(String, Option<String>, Answer),
}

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

        let wanted = Arc::new(Wanted {
            home: home.clone(),
            include: settings.include,
            exclude: settings.exclude,
            private_events: settings.private_events,
        });
        let listening = (inbox.clone(), wanted.clone());
        let listener = home.bus().async_listen_dyn(
            "state_changed",
            Arc::new(move |event| {
                let (inbox, wanted) = &listening;
                if let Some(report) = read(event, wanted) {
                    inbox.put(report);
                }
            }),
        );
        for state in home.states().all(None) {
            let attribute = |name: &str| state.attributes.get(name);
            let is_restored = attribute(ATTR_RESTORED).is_some();
            let is_wanted = !is_restored && wanted.has(&state.entity_id, attribute);
            let said = Some(state.state.as_str().into());
            if let Some(report) = report(&state.entity_id, said, attribute, is_wanted) {
                inbox.put(report);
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
    /// somebody holds it, also after the recorder has stopped; until then no
    /// other recorder can start in the same folder.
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

    /// Have the history of the entity `id` go on under the id `to`, with that
    /// of its attributes: somebody has given it another one. If there is a
    /// history under `to` already, the two become one.
    ///
    /// What happened before the call is moved, what happens afterwards is
    /// not. It can take some seconds.
    ///
    /// # Errors
    /// [`HistoryError::NotMoved`]: the disk did not take all of it, and it is
    /// tried again.
    pub async fn rename(&self, id: &str, to: &str) -> Result<(), HistoryError> {
        self.move_history(id, Some(to.to_owned())).await
    }

    /// Take out the history of the entity `id`, with that of its attributes.
    /// What happens afterwards begins a new one.
    ///
    /// # Errors
    /// As for [`rename`](Self::rename).
    pub async fn remove(&self, id: &str) -> Result<(), HistoryError> {
        self.move_history(id, None).await
    }

    async fn move_history(&self, id: &str, to: Option<String>) -> Result<(), HistoryError> {
        let moved = self.order(|answer| Order::Move(id.to_owned(), to, answer));
        moved.await.map_err(|reason| HistoryError::NotMoved {
            folder: self.folder.clone(),
            reason,
        })
    }

    async fn order(&self, order: impl FnOnce(Answer) -> Order + Send) -> io::Result<()> {
        let (answer, answered) = oneshot::channel();
        let ended = || io::Error::other("the history had ended before");
        self.orders.send(order(answer)).map_err(|_| ended())?;
        answered.await.unwrap_or_else(|_| Err(ended()))
    }

    /// Write down what has happened up to now, and stop.
    ///
    /// # Errors
    /// [`HistoryError::NotSaved`]: it has stopped, and what happened last is
    /// not on the disk.
    pub async fn stop(self) -> Result<(), HistoryError> {
        drop(self.listener);
        let (answer, saved) = oneshot::channel();
        let ordered = self.orders.send(Order::Stop(answer));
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

/// Of what there is a history.
struct Wanted {
    home: Home,
    include: Choice,
    exclude: Choice,
    private_events: BTreeSet<String>,
}

impl Wanted {
    /// Whether the entity `id` with these attributes is to be recorded.
    fn has<'a>(&self, id: &str, attribute: impl Fn(&'static str) -> Option<&'a Json>) -> bool {
        wants(&self.include, &self.exclude, id)
            && !self.is_private_event(attribute("event_types"))
            && !self.has_somebody(attribute("entity_id"))
    }

    /// Whether something that can be of these `types` can be one of the private
    /// events. The home knows that of an `event` also while nobody can reach it.
    fn is_private_event(&self, types: Option<&Json>) -> bool {
        let mut types = words(types).into_iter();
        types.any(|one| self.private_events.contains(&one))
    }

    /// Whether one of the `members` of a group is private, also in a group among
    /// them. A family says where somebody is, and with one person in it who.
    fn has_somebody(&self, members: Option<&Json>) -> bool {
        let (mut left, mut seen) = (words(members), BTreeSet::new());
        while let Some(id) = left.pop() {
            if is_private(&id) {
                return true;
            }
            if id.starts_with("group.") && seen.insert(id.clone()) {
                if let Some(group) = self.home.states().get(&id) {
                    left.extend(words(group.attributes.get("entity_id")));
                }
            }
        }
        false
    }
}

/// The words in `list`.
fn words(list: Option<&Json>) -> Vec<String> {
    let words = list.and_then(Json::as_array).into_iter().flatten();
    let words = words.filter_map(Json::as_str);
    words.map(str::to_owned).collect()
}

/// What a `state_changed` says, `None` if it is of no interest.
fn read(event: &Event, wanted: &Wanted) -> Option<Report> {
    let entity_id = event.data.get("entity_id")?.as_str()?;
    let state = |name| event.data.get(name).filter(|state| !state.is_null());
    let new = state("new_state");
    // One that is taken out says with its last state what it was.
    let last = new.or_else(|| state("old_state"));
    let is_wanted = wanted.has(entity_id, |name| last?.get("attributes")?.get(name));
    let attribute = |name: &str| new?.get("attributes")?.get(name);
    let state = match new {
        Some(new) => Some(new.get("state")?.as_str()?.into()),
        None => None,
    };
    report(entity_id, state, attribute, is_wanted)
}

/// What there is to write down about an entity that has the state `state`. Of a
/// password it is only that it is one, also if it is not wanted: it may have
/// been written down before.
fn report<'a>(
    entity_id: &str,
    state: Option<Arc<str>>,
    attribute: impl Fn(&str) -> Option<&'a Json> + Copy,
    is_wanted: bool,
) -> Option<Report> {
    let mode = attribute("mode").and_then(Json::as_str);
    let is_password = is_text(entity_id) && mode == Some("password");
    if !is_password && !is_wanted {
        return None;
    }
    Some(Report {
        entity_id: entity_id.into(),
        steady: steady(),
        state: state.filter(|_| !is_password),
        is_password,
        description: described(attribute),
        parts: parts(entity_id, attribute),
    })
}

/// The attributes of the entity `id` that are kept, as far as it has them.
fn parts<'a>(
    id: &str,
    attribute: impl Fn(&'static str) -> Option<&'a Json>,
) -> Vec<(&'static str, Value)> {
    let kept = attributes::kept(id);
    kept.filter_map(|(name, _)| Some((name, attributes::value(attribute(name)?)?)))
        .collect()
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
