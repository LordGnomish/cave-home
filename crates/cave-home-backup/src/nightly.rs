// SPDX-License-Identifier: Apache-2.0
//! The copies that a running home makes by itself, and what it says about them.
//!
//! The home has two entities for that, by which a page shows it and a rule
//! hears of it:
//!
//! - `sensor.last_backup`, a timestamp: when the last good copy was made, with
//!   `file`, `folder`, `bytes` and `next`.
//! - `binary_sensor.backup_problem`: `on` while something is wrong, with the
//!   sentence for the family as `reason` and the word for it, a [`Kind`], as
//!   `kind`. A copy that lacks something is wrong as well, and so is that there is
//!   no place for the copies yet: from the first night on that went by without
//!   one, and not while somebody still sets the home up.
//!
//! After each copy there is an event, `backup_made` with `made`, `file`,
//! `folder` and `bytes`, or `backup_failed` with `reason` and `kind`.

use crate::backup::Backup;
use crate::error::{BackupError, Kind};
use crate::night::{END, FIRST, Moment, last, next, quiet_minute};
use crate::settings::{Made, Status};
use cave_home_hub::{Attributes, Context, Event, EventOrigin, Home, NewEntity, Refused};
use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

/// Where the two entities come from. They are about the home itself, and no device.
pub const PLATFORM: &str = "backup";

/// When a home makes its copies. The hours of the night are not to be chosen:
/// it is a minute between ten past three and ten to five.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NightlySettings {
    /// How often the home looks at its clock, and at what the commands of the
    /// program have changed.
    pub look_every: Duration,
    /// How long after the start a copy is made at the earliest. The devices
    /// come first.
    pub not_before: Duration,
    /// How long after a copy that has failed the next one is tried. That
    /// somebody was making one with the command is no failure.
    pub again_after: Duration,
    /// After what time a copy that is still being made is a problem: a drive
    /// may stop answering without an error.
    pub too_long: Duration,
}

impl Default for NightlySettings {
    /// Every half minute, ten minutes, an hour and six hours.
    fn default() -> Self {
        Self {
            look_every: Duration::from_secs(30),
            not_before: Duration::from_secs(10 * 60),
            again_after: Duration::from_secs(3_600),
            too_long: Duration::from_secs(6 * 3_600),
        }
    }
}

/// How long a stop waits for a copy to come to its end. A drive that does not
/// answer would hold the home for ever, and the other parts of the home have to
/// end after this one.
const PATIENCE: Duration = Duration::from_secs(5);

/// How the copies are doing at this moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// How the last ones went.
    pub status: Status,
    /// When the next one is made, `None` if nobody has chosen a place yet.
    pub next: Option<Timestamp>,
    pub is_being_made: bool,
    /// What is wrong now, as a sentence for the family.
    pub problem: Option<String>,
    /// The same in a word.
    pub kind: Option<Kind>,
}

impl State {
    fn is_wrong(&mut self, kind: Kind, what: String) {
        (self.kind, self.problem) = (Some(kind), Some(what));
    }
}

/// Makes a copy every night, until it is [stopped](Self::stop).
#[derive(Debug)]
#[must_use = "a home whose copies nobody holds makes none"]
pub struct Nightly {
    orders: mpsc::Sender<Order>,
    state: Arc<Mutex<State>>,
    task: JoinHandle<()>,
}

enum Order {
    /// Make one now, and say how that went.
    Copy(oneshot::Sender<Result<Made, BackupError>>),
    Stop,
}

impl Nightly {
    /// Make the copies of `backup` by the clock of `home`, on the runtime this
    /// is called on.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn start(home: &Home, backup: Backup, settings: NightlySettings) -> Result<Self, Refused> {
        let entity = |domain: &str, id: &str, name: &str| {
            let entity = NewEntity {
                platform: PLATFORM.to_owned(),
                unique_id: id.to_owned(),
                domain: domain.to_owned(),
                name: name.to_owned(),
                device: None,
            };
            home.add_entity(entity, None)
        };
        let sensor = entity("sensor", "last", "Last backup")?;
        let problem = entity("binary_sensor", "problem", "Backup problem")?;
        let state = Arc::default();
        let (orders, ordered) = mpsc::channel(8);
        let copies = Copies {
            backup: backup.by_clock(home.clock().clone()),
            home: home.clone(),
            settings,
            not_before: now(home) + signed(settings.not_before),
            running: home.clock().running(),
            sensor,
            problem,
            shown: None,
            state: Arc::clone(&state),
            last: None,
        };
        Ok(Self {
            orders,
            state,
            task: tokio::spawn(copies.run(ordered)),
        })
    }

    /// How the copies are doing.
    #[must_use]
    pub fn state(&self) -> State {
        let state = self.state.lock();
        state.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Make a copy now: because a person wants one, or before the program is
    /// replaced by a newer one. Returns when it is there.
    ///
    /// # Errors
    /// Those of [`Backup::make`].
    pub async fn copy_now(&self) -> Result<Made, BackupError> {
        let (sender, made) = oneshot::channel();
        if self.orders.send(Order::Copy(sender)).await.is_err() {
            return Err(BackupError::Stopped);
        }
        made.await.unwrap_or(Err(BackupError::Stopped))
    }

    /// Make no more copies. One that is being made ends soon, and nothing is
    /// left of it.
    pub async fn stop(self) {
        if self.orders.send(Order::Stop).await.is_ok() {
            let _ = self.task.await;
        }
    }
}

fn now(home: &Home) -> Timestamp {
    Timestamp::from_second(home.clock().now().unix_timestamp()).unwrap_or_default()
}

fn signed(time: Duration) -> SignedDuration {
    SignedDuration::try_from(time).unwrap_or(SignedDuration::MAX)
}

/// A copy that is being made on a thread of its own.
struct Running {
    result: oneshot::Receiver<Result<Made, BackupError>>,
    /// Who wants to know.
    asked: Option<oneshot::Sender<Result<Made, BackupError>>>,
    since: Timestamp,
}

struct Copies {
    backup: Backup,
    home: Home,
    settings: NightlySettings,
    not_before: Timestamp,
    /// How long the clock had been running at the start, which nobody can set.
    running: Duration,
    sensor: String,
    problem: String,
    /// What the entities say.
    shown: Option<State>,
    state: Arc<Mutex<State>>,
    /// When the last attempt here ended, and whether it went well. The file says so too,
    /// unless the disk of the home is full: then this keeps the home from
    /// trying again every moment.
    last: Option<(Timestamp, bool)>,
}

impl Copies {
    async fn run(mut self, mut orders: mpsc::Receiver<Order>) {
        let mut running: Option<Running> = None;
        // The command was at the copies a moment ago. This home asks again when
        // it looks at its clock the next time.
        let mut is_waiting = false;
        loop {
            let looked = self.look(running.as_ref()).await;
            if running.is_none() && looked.is_due && !is_waiting {
                running = Some(self.begin(None));
                continue;
            }
            tokio::select! {
                result = ended(&mut running) => {
                    let asked = running.take().and_then(|running| running.asked);
                    is_waiting = matches!(result, Err(BackupError::Busy));
                    // The state first: whoever asked may look at it next.
                    if !is_waiting && !matches!(result, Err(BackupError::NoPlaceChosen)) {
                        self.last = Some((now(&self.home), result.is_ok()));
                    }
                    self.say(&result);
                    self.look(None).await;
                    if let Some(asked) = asked {
                        let _ = asked.send(result);
                    }
                }
                order = orders.recv() => match order {
                    Some(Order::Copy(asked)) if running.is_none() => {
                        running = Some(self.begin(Some(asked)));
                    }
                    Some(Order::Copy(asked)) => drop(asked.send(Err(BackupError::Busy))),
                    // Nobody holds it any more, or somebody says so.
                    Some(Order::Stop) | None => break,
                },
                () = sleep(self.settings.look_every) => is_waiting = false,
            }
        }
        self.backup.stop();
        if running.is_some() {
            let _ = timeout(PATIENCE, ended(&mut running)).await;
        }
    }

    /// Make a copy on a thread of its own. The runtime waits for its own
    /// threads when it ends, and this one may never come to its end.
    fn begin(&self, asked: Option<oneshot::Sender<Result<Made, BackupError>>>) -> Running {
        let (sender, result) = oneshot::channel();
        let backup = self.backup.clone();
        let started = thread::Builder::new()
            .name("backup".to_owned())
            .spawn(move || {
                // Everybody else in the home goes first. On Linux this is about
                // the thread, and it is only a wish.
                #[cfg(target_os = "linux")]
                let _ = rustix::process::nice(10);
                let _ = sender.send(backup.make());
            });
        if let Err(error) = started {
            tracing::error!(
                target: "cave_home_backup",
                "this computer cannot make a copy of your home at the moment ({error})"
            );
        }
        Running {
            result,
            asked,
            since: now(&self.home),
        }
    }

    /// Look at the clock and at the files, which another program may have
    /// changed, and have the entities say what is so.
    async fn look(&mut self, running: Option<&Running>) -> Looked {
        let backup = self.backup.clone();
        // It reads two small files, on a disk that may be slow.
        let found = tokio::task::spawn_blocking(move || Found::read(&backup)).await;
        let found = found.unwrap_or_else(|error| {
            let path = self.backup.data_dir().to_owned();
            let reason = io::Error::other(error);
            Err(BackupError::Settings { path, reason })
        });
        let now = now(&self.home);
        // The clock may have been wrong at the start: it is never longer than that.
        self.not_before = self.not_before.min(now + signed(self.settings.not_before));
        let mut state = State {
            is_being_made: running.is_some(),
            ..State::default()
        };
        let mut is_due = false;
        match found {
            Ok(Found { status, home: None }) => {
                let known = status.ok().and_then(|status| status.without_place_since);
                if self.has_gone_without(known, now).await {
                    let error = BackupError::NoPlaceChosen;
                    state.is_wrong(error.kind(), error.to_string());
                }
            }
            Ok(Found {
                status,
                home: Some(home),
            }) => {
                let (status, unknown) = match status {
                    Ok(status) => (status, None),
                    Err(error) => (Status::default(), Some((error.kind(), error.to_string()))),
                };
                let mut good = status.last_good.as_ref().map(|good| good.made);
                let mut failed = status.problem.as_ref().map(|problem| problem.tried);
                let problem = status.problem.as_ref();
                let problem = problem.map(|problem| (problem.kind, problem.what.clone()));
                let lacks = || {
                    let warning = status.last_good.as_ref().and_then(Made::warning);
                    warning.map(|warning| (Kind::Incomplete, warning))
                };
                if let Some((kind, what)) = problem.or(unknown).or_else(lacks) {
                    state.is_wrong(kind, what);
                }
                match &self.last {
                    Some((at, true)) => good = good.max(Some(*at)),
                    Some((at, false)) => failed = failed.max(Some(*at)),
                    None => {}
                }
                let zone = self.backup.zone();
                let minute = quiet_minute(&home);
                state.next = next(now, &zone, minute);
                is_due = now >= self.not_before
                    && last(now, &zone, minute).is_some_and(|night| {
                        Moment {
                            now,
                            since: last(night, &zone, FIRST).unwrap_or(night),
                            last_good: good,
                            failed,
                            again_after: signed(self.settings.again_after),
                        }
                        .is_due()
                    });
                state.status = status;
            }
            Err(error) => state.is_wrong(error.kind(), error.to_string()),
        }
        if running.is_some_and(|it| now.duration_since(it.since) > signed(self.settings.too_long)) {
            let what = "the copy of your home takes unusually long — check the stick or the drive \
                        it goes to";
            state.is_wrong(Kind::TooLong, what.to_owned());
        }
        if self.shown.as_ref() != Some(&state) {
            let is_said = self.shown.as_ref().and_then(|shown| shown.kind) == state.kind;
            if let (Some(Kind::NoPlace), Some(what), false) = (state.kind, &state.problem, is_said)
            {
                tracing::warn!(target: "cave_home_backup", "{what}");
            }
            self.show(&state);
            *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state.clone();
            self.shown = Some(state);
        }
        Looked { is_due }
    }

    /// Whether a night has gone by since the home goes without a place for its
    /// copies. `known` is since when it does, if an earlier start has written that
    /// down.
    async fn has_gone_without(&self, known: Option<Timestamp>, now: Timestamp) -> bool {
        // Not the time of the start as the clock showed it then: a small computer
        // has the wrong day until the network tells it.
        let running = self.home.clock().running().saturating_sub(self.running);
        let since = known.filter(|known| *known <= now);
        let since = since.unwrap_or_else(|| now - signed(running));
        if known != Some(since) && now >= self.not_before {
            let backup = self.backup.clone();
            let kept = move || backup.goes_without_place(since);
            // Without it the next start begins to count anew.
            if let Ok(Err(error)) = tokio::task::spawn_blocking(kept).await {
                tracing::debug!(target: "cave_home_backup", "{error}");
            }
        }
        last(now, &self.backup.zone(), END).is_some_and(|night| night > since)
    }

    fn show(&self, state: &State) {
        let mut attributes = Attributes::from([("device_class".to_owned(), json!("timestamp"))]);
        let mut when = "unknown".to_owned();
        if let Some(made) = &state.status.last_good {
            when = written(made.made);
            attributes.extend(about(made));
        }
        if let Some(next) = state.next {
            attributes.insert("next".to_owned(), json!(written(next)));
        }
        let sensor = self.home.report(&self.sensor, &when, attributes);

        let mut attributes = Attributes::from([("device_class".to_owned(), json!("problem"))]);
        if let Some((reason, kind)) = state.problem.as_ref().zip(state.kind) {
            attributes.insert("reason".to_owned(), json!(reason));
            attributes.insert("kind".to_owned(), json!(kind));
        }
        let is_wrong = if state.problem.is_some() { "on" } else { "off" };
        let problem = self.home.report(&self.problem, is_wrong, attributes);
        // A home that has stopped shows nothing any more.
        for error in [sensor, problem].into_iter().filter_map(Result::err) {
            tracing::debug!(target: "cave_home_backup", "{error}");
        }
    }

    /// Tell everybody how a copy went.
    fn say(&self, result: &Result<Made, BackupError>) {
        let (name, data) = match result {
            Ok(made) => {
                tracing::info!(
                    target: "cave_home_backup",
                    "there is a new copy of your home: `{}`",
                    made.folder.join(&made.name).display()
                );
                let mut data = about(made);
                data.insert("made".to_owned(), json!(written(made.made)));
                ("backup_made", data)
            }
            // Whoever asked for it gets an answer. The family has nothing to do.
            Err(BackupError::Stopped | BackupError::Busy | BackupError::NoPlaceChosen) => return,
            Err(error) => {
                tracing::error!(target: "cave_home_backup", "{error}");
                let data = [
                    ("reason", json!(error.to_string())),
                    ("kind", json!(error.kind())),
                ];
                (
                    "backup_failed",
                    data.map(|(name, value)| (name.to_owned(), value)).into(),
                )
            }
        };
        let event = Event::new(
            name.to_owned(),
            json!(data),
            EventOrigin::Local,
            Context::new(),
        );
        self.home.bus().fire(event);
    }
}

struct Looked {
    is_due: bool,
}

/// What the files say.
struct Found {
    status: Result<Status, BackupError>,
    /// The number of the home, `None` without a place for its copies.
    home: Option<String>,
}

impl Found {
    fn read(backup: &Backup) -> Result<Self, BackupError> {
        let home = match backup.settings() {
            Ok(settings) => Some(settings.home),
            Err(BackupError::NoPlaceChosen) => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            status: backup.status(),
            home,
        })
    }
}

/// How the copy that is being made has ended. Without one this never returns.
async fn ended(running: &mut Option<Running>) -> Result<Made, BackupError> {
    match running {
        // A thread that could not start has said so.
        Some(running) => (&mut running.result)
            .await
            .unwrap_or(Err(BackupError::Stopped)),
        None => std::future::pending().await,
    }
}

fn about(made: &Made) -> Attributes {
    Attributes::from([
        ("file".to_owned(), json!(made.name)),
        ("folder".to_owned(), json!(made.folder.to_string_lossy())),
        ("bytes".to_owned(), json!(made.bytes)),
        ("left_out".to_owned(), json!(made.left_out)),
    ])
}

/// A time the way Home Assistant writes the state of a timestamp.
fn written(time: Timestamp) -> String {
    time.strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}
