// SPDX-License-Identifier: Apache-2.0
//! The bridges of the home, each with a connection of its own.
//!
//! Which ones there are is in the data folder. Somebody looks there again and
//! again, so that one that is paired or forgotten while the home runs comes or
//! goes without a new start.

use super::claims::{Claims, Fate};
use super::devices::{Connection, HueConfig, HueStatus, Pace, Shared};
use super::pairing::{self, PairedBridge, StoredError};
use super::scenes::{self, Scenes};
use super::view::PLATFORM;
use cave_home_hub::Home;
use cave_home_hub::service::ServiceHandle;
use parking_lot::Mutex;
use std::collections::BTreeSet;
use std::sync::Arc;
use tokio::sync::{Notify, oneshot};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::sleep;

/// The lamps, sensors and buttons of the paired bridges in the home, for as
/// long as this is not stopped. One that is only dropped ends as well, and its
/// lamps then stay as they were last.
#[derive(Debug)]
pub struct HueDevices {
    bridges: List,
    /// Dropped to end the task.
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

/// The bridges at the moment, the one that was paired first before the others.
type List = Arc<Mutex<Vec<Arc<Shared>>>>;

/// A bridge of the home, and how it is with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeState {
    /// Its id, 12 small hexadecimal digits.
    pub bridge_id: String,
    /// Its address.
    pub host: String,
    pub status: HueStatus,
}

impl HueDevices {
    /// Connect `home` with the bridges that were paired in the data folder.
    ///
    /// It does not wait for them: a bridge may start later than the home. One
    /// that is paired later is connected then. To be called in a tokio
    /// runtime.
    ///
    /// # Errors
    /// No bridge has been paired, or what is known of it cannot be read. That
    /// is no error as long as there is another one that can be used.
    pub fn start(config: &HueConfig, home: &Home) -> Result<Self, StoredError> {
        Self::start_at(config, home, Pace::default())
    }

    pub(super) fn start_at(
        config: &HueConfig,
        home: &Home,
        pace: Pace,
    ) -> Result<Self, StoredError> {
        let mut found = PairedBridge::all(&config.data_dir);
        if found.iter().all(Result::is_err) {
            // The lamps of the last bridge are still to be removed after a
            // person has had it forgotten. If only its file is missing, they
            // stay.
            let mut marked = pairing::marked(&config.data_dir);
            if found.is_empty() && home.own_entities(PLATFORM).is_empty() {
                // That was done before the last stop.
                let folder = &config.data_dir;
                marked.retain(|id| {
                    let gone = pairing::no_longer_known(folder, id);
                    gone.and_then(|()| pairing::unmark(folder, id)).is_err()
                });
            }
            let is_forgotten = !marked.is_empty();
            match found.pop() {
                Some(Err(error)) => return Err(error),
                _ if !is_forgotten => return Err(StoredError::NotPaired),
                _ => {}
            }
        }
        let bridges = List::default();
        let scenes = Scenes::default();
        let mut keeper = Keeper {
            // A home that has stopped offers nothing, and the task ends soon.
            service: scenes::offer(home, &scenes).ok(),
            home: home.clone(),
            config: config.clone(),
            pace,
            scenes,
            claims: Claims::default(),
            bridges: bridges.clone(),
            running: Vec::new(),
            unusable: BTreeSet::new(),
            ended: Arc::default(),
        };
        keeper.note(&found);
        for paired in found.into_iter().flatten() {
            keeper.connect(paired);
        }
        let folder = &keeper.config.data_dir;
        keeper.miss(&pairing::known(folder), &pairing::marked(folder));
        keeper.list();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            tokio::select! {
                () = keeper.run() => {}
                _ = stopped => {}
            }
            keeper.end().await;
        });
        Ok(Self {
            bridges,
            stop: Some(stop),
            task: Some(task),
        })
    }

    /// The bridges at the moment, the one that was paired first before the
    /// others.
    #[must_use]
    pub fn bridges(&self) -> Vec<BridgeState> {
        let bridges = self.bridges.lock();
        bridges.iter().map(|bridge| bridge.state()).collect()
    }

    /// End the connections, and wait until they have ended. The lamps are not
    /// available then.
    pub async fn stop(mut self) {
        drop(self.stop.take());
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for HueDevices {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            for bridge in &*self.bridges.lock() {
                bridge.link.is_up(false);
            }
        }
    }
}

/// What the task has.
struct Keeper {
    /// That for scenes, until the end.
    service: Option<ServiceHandle>,
    home: Home,
    config: HueConfig,
    pace: Pace,
    scenes: Scenes,
    claims: Claims,
    bridges: List,
    running: Vec<Running>,
    /// What was the matter with the files when somebody looked last.
    unusable: BTreeSet<String>,
    /// Told when a connection has ended by itself.
    ended: Arc<Notify>,
}

/// A bridge with its connection. Whoever drops it ends that at once.
struct Running {
    /// As it is in the data folder.
    paired: PairedBridge,
    shared: Arc<Shared>,
    /// Told to forget the bridge, or dropped to end the connection.
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl Running {
    /// End the connection. The lamps leave the home if `is_forgotten`.
    async fn stop(&mut self, is_forgotten: bool) {
        if let Some(stop) = self.stop.take().filter(|_| is_forgotten) {
            let _ = stop.send(());
        }
        if let Some(task) = &mut self.task {
            let _ = task.await;
            self.task = None;
        }
    }

    /// Whether it is another connection that `paired` needs: the bridge was
    /// paired once more. That it has another address was found by this one
    /// itself, if it is the address it has.
    fn is_out_of_date(&self, paired: &PairedBridge) -> bool {
        self.paired != *paired && *self.shared.paired.lock() != *paired
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

impl Keeper {
    /// Look after the bridges until the home stops.
    async fn run(&mut self) {
        loop {
            tokio::select! {
                () = sleep(self.pace.look_for_bridges) => {}
                () = self.ended.notified() => return,
            }
            let folder = self.config.data_dir.clone();
            // The marks come first: a file goes before its mark is there.
            let look = move || (pairing::marked(&folder), PairedBridge::all(&folder));
            if let Ok((marked, found)) = spawn_blocking(look).await {
                self.see(found, &marked).await;
            }
        }
    }

    /// Have the bridges that are in the data folder, and no others. The ones in
    /// `marked` are to be forgotten.
    async fn see(
        &mut self,
        found: Vec<Result<PairedBridge, StoredError>>,
        marked: &BTreeSet<String>,
    ) {
        self.note(&found);
        let found: Vec<PairedBridge> = found.into_iter().flatten().collect();
        let mut has_changed = false;
        // What is in a file that cannot be read may be any of them.
        for place in (0..self.running.len()).rev() {
            let running = &mut self.running[place];
            let id = running.paired.bridge_id().to_owned();
            let is_gone = match found.iter().find(|paired| paired.bridge_id() == id) {
                Some(paired) if !running.is_out_of_date(paired) => {
                    running.paired = paired.clone();
                    continue;
                }
                None if !self.unusable.is_empty() => continue,
                paired => paired.is_none(),
            };
            // Without a word of a person its lamps stay, and nobody takes them
            // for those of no bridge.
            let is_forgotten = is_gone && marked.contains(&id);
            running.stop(is_forgotten).await;
            self.running.remove(place);
            if is_forgotten {
                self.claims.remove(&id);
            }
            has_changed = true;
        }
        let is_there = |id: &String| found.iter().any(|paired| paired.bridge_id() == id);
        let (outdated, to_forget): (Vec<String>, Vec<String>) =
            marked.iter().cloned().partition(is_there);
        // An earlier version pairs a bridge again and leaves the mark there.
        self.unmark(outdated, false).await;
        let order: Vec<String> = found.iter().map(|one| one.bridge_id().to_owned()).collect();
        for paired in found {
            let id = paired.bridge_id();
            if !self.running.iter().any(|one| one.paired.bridge_id() == id) {
                has_changed |= self.connect(paired);
            }
        }
        if has_changed {
            let place = |one: &Running| order.iter().position(|id| id == one.paired.bridge_id());
            // One whose file cannot be read just now comes after the others.
            self.running
                .sort_by_key(|one| place(one).unwrap_or(order.len()));
            self.list();
            self.all_look();
        }
        if !to_forget.is_empty() && self.unusable.is_empty() {
            self.forget(to_forget).await;
        }
    }

    /// Have nothing in the home of the bridges `ids`, whose files are gone.
    /// While there are others, these see to what nobody has.
    async fn forget(&self, ids: Vec<String>) {
        for id in &ids {
            self.claims.remove(id);
        }
        if self.running.is_empty() {
            self.remove_the_rest();
            if !self.home.own_entities(PLATFORM).is_empty() {
                return;
            }
        }
        self.all_look();
        self.unmark(ids, true).await;
    }

    /// Remove the marks that the bridges `ids` are to be forgotten, and with
    /// `are_gone` also those that they are a part of the home.
    async fn unmark(&self, ids: Vec<String>, are_gone: bool) {
        if ids.is_empty() {
            return;
        }
        let folder = self.config.data_dir.clone();
        let unmark = move || {
            for id in ids {
                let gone = if are_gone {
                    pairing::no_longer_known(&folder, &id)
                } else {
                    Ok(())
                };
                if let Err(error) = gone.and_then(|()| pairing::unmark(&folder, &id)) {
                    tracing::warn!(
                        target: "cave_home_hue",
                        "what is left of a bridge that is gone cannot be removed ({error}) — make \
                         the data folder writable for cave-home"
                    );
                }
            }
        };
        let _ = spawn_blocking(unmark).await;
    }

    /// Say which bridges are missing: they are a part of the home, and their
    /// files are lost. Their lamps stay until a person says something else.
    fn miss(&self, known: &BTreeSet<String>, marked: &BTreeSet<String>) {
        for id in known {
            let is_running = self.running.iter().any(|one| one.paired.bridge_id() == id);
            let is_forgotten = marked.iter().any(|digits| id.ends_with(digits.as_str()));
            if !is_running && !is_forgotten {
                self.claims.add(id);
                if !self.unusable.is_empty() {
                    // Its file may be there and damaged, and that has been said.
                    continue;
                }
                let digits = pairing::digits(id);
                tracing::warn!(target: "cave_home_hue", "nobody can say how to reach the bridge {digits}: its file is missing. Pair it again, or have the home forget it");
            }
        }
    }

    /// Note which files cannot be used, and say so once.
    fn note(&mut self, found: &[Result<PairedBridge, StoredError>]) {
        let errors = found.iter().filter_map(|one| one.as_ref().err());
        let unusable: BTreeSet<String> = errors.map(ToString::to_string).collect();
        for error in unusable.difference(&self.unusable) {
            tracing::warn!(target: "cave_home_hue", "{error}");
        }
        self.claims.is_unclear(!unusable.is_empty());
        let was_unclear = !self.unusable.is_empty();
        self.unusable = unusable;
        if was_unclear && self.unusable.is_empty() {
            self.all_look();
        }
    }

    /// Have every bridge look: there may be something now that none has.
    fn all_look(&self) {
        for running in &self.running {
            running.shared.link.troubled.notify_one();
        }
    }

    /// Returns whether there is a connection to `paired` now.
    fn connect(&mut self, paired: PairedBridge) -> bool {
        // Also if that fails: the bridge has lamps in the home.
        self.claims.add(paired.bridge_id());
        if let Err(error) = pairing::remember(&self.config.data_dir, paired.bridge_id()) {
            tracing::warn!(target: "cave_home_hue", "a Hue bridge cannot be remembered: {error} — make the data folder writable for cave-home");
        }
        let config = &self.config;
        let (home, scenes, claims) = (&self.home, &self.scenes, &self.claims);
        let made = Connection::new(&paired, config, home, scenes, claims, self.pace);
        let connection = match made {
            Ok(connection) => connection,
            Err(error) => {
                tracing::warn!(
                    target: "cave_home_hue",
                    "a Hue bridge cannot be connected: {error} — pair it again with `cave-home \
                     hue pair`"
                );
                return false;
            }
        };
        let shared = connection.shared.clone();
        let (stop, stopped) = oneshot::channel::<()>();
        let ended = self.ended.clone();
        let task = tokio::spawn(connection.run_until(stopped, ended));
        self.running.push(Running {
            paired,
            shared,
            stop: Some(stop),
            task: Some(task),
        });
        true
    }

    /// Say which bridges there are.
    fn list(&self) {
        let shared = self.running.iter().map(|running| running.shared.clone());
        *self.bridges.lock() = shared.collect();
    }

    /// There is no bridge, so nothing in the home is of one.
    fn remove_the_rest(&self) {
        for own in self.home.own_entities(PLATFORM) {
            let key = (own.domain().to_owned(), own.unique_id().to_owned());
            if self.claims.fate(None, &key, self.pace.look_again) == Fate::Goes {
                let _ = own.remove();
            }
        }
    }

    async fn end(&mut self) {
        self.service = None;
        for running in &mut self.running {
            drop(running.stop.take());
        }
        for running in &mut self.running {
            running.stop(false).await;
        }
    }
}
