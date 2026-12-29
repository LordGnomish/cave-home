// SPDX-License-Identifier: Apache-2.0
//! The home from its start to its stop.

use crate::abilities::AbilitiesFile;
use crate::automations::Automations;
use crate::bus::HomeBus;
use crate::entity::Adapter;
use crate::known::{Known, object_id};
use crate::saving::Due;
use crate::services::callers::Callers;
use crate::storage::HomeFile;
use crate::views::{Areas, Devices, Entities, States};
use crate::{DataFolder, HomeError, Refused, services};
use cave_home_automation::automation::{AutomationConfig, AutomationEngine, AutomationHandle};
use cave_home_automation::clock::Clock;
use cave_home_automation::scene::SceneRegistry;
use cave_home_automation::script::ScriptContext;
use cave_home_automation::{EventBus, ServiceRegistry, StateMachine};
use parking_lot::{Mutex, ReentrantMutex, ReentrantMutexGuard, RwLock};
use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::runtime::{Builder, Handle, Runtime};

/// How long a change waits for the next one before it is written: a new
/// device brings several at once.
const SOON: Duration = Duration::from_secs(1);

/// The same for what a device can do. Nothing is lost with it, and a player may say
/// something else about it with every song.
const LATER: Duration = Duration::from_secs(60);

/// How long the stop waits for a task that does not let go of its thread. It
/// is as long as device messaging waits for a device that does not read.
pub const PATIENCE: Duration = Duration::from_secs(5);

/// The settings of a home.
///
/// It goes by the clock and the time zone of the computer. In another time
/// zone it goes by the clock given to [`PreparedHome::with_clock`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeConfig {
    /// The data folder. The home keeps [`FILE_NAME`](crate::FILE_NAME) in it,
    /// and what its devices can do.
    pub data_dir: PathBuf,
}

/// The running home. There is one in the process (ADR-035); a clone is the
/// same home.
///
/// It is to be stopped ([`stop`](Self::stop)). One that is only dropped ends
/// as well, and does not save what has changed last. If something that it holds,
/// a [`Control`](crate::Control) or a listener say, holds the home, then only a
/// stop ends it.
#[derive(Clone)]
pub struct Home {
    pub(crate) inner: Arc<Inner>,
}

/// A home that can start: what it knows has been read, and nothing of it runs
/// yet.
///
/// Whatever can go wrong has not, so a program can make sure of that before it
/// starts something else, and start the home later.
#[derive(Debug)]
#[must_use = "the home has not been started"]
pub struct PreparedHome(Home);

/// What the clones of a [`Home`] share.
pub struct Inner {
    pub bus: Arc<dyn EventBus>,
    pub states: Arc<StateMachine>,
    pub services: Arc<ServiceRegistry>,
    pub engine: AutomationEngine,
    /// Whose the calls are.
    pub callers: Callers,
    /// What keeps the triggers of each automation alive, by its id.
    pub rules: Mutex<HashMap<String, AutomationHandle>>,
    pub known: RwLock<Known>,
    /// The entities that have been added since the start.
    pub adapters: Mutex<HashMap<String, Adapter>>,
    /// Whether the home runs. Whoever changes it holds this: see
    /// [`turn`](Self::turn).
    running: Arc<ReentrantMutex<Cell<bool>>>,
    /// The way to start something in the home.
    pub tasks: Handle,
    /// Whether the rules have been told that the home stops.
    pub is_told: AtomicBool,
    due_names: Due,
    pub due_abilities: Due,
    /// `None` once the home has stopped: another one may have the folder.
    files: Mutex<Option<Files>>,
    file_path: PathBuf,
    /// Where everything runs that the home starts, `None` once it has stopped.
    runtime: Mutex<Option<Runtime>>,
}

/// What the home writes.
struct Files {
    names: HomeFile,
    abilities: AbilitiesFile,
}

/// One of the two.
#[derive(Clone, Copy)]
enum Which {
    Names,
    Abilities,
}

impl Files {
    /// Have what is `known` in the file that is meant. Without that of what the
    /// devices can do a home does well, so there is no error in it.
    fn save(&mut self, which: Which, known: &RwLock<Known>) -> io::Result<()> {
        match which {
            Which::Names => {
                let names = known.read().to_stored();
                self.names.save(names)
            }
            Which::Abilities => {
                let abilities = known.read().able();
                self.abilities.save(abilities);
                Ok(())
            }
        }
    }
}

impl Home {
    /// Read what the home in the folder of `config` knows. A folder without
    /// that file is a new home.
    ///
    /// # Errors
    /// The home cannot start, for a reason that is a sentence for the person
    /// at the hub, another home in the same folder for instance. A file that is
    /// there has not been changed.
    pub fn prepare(config: HomeConfig) -> Result<PreparedHome, HomeError> {
        let folder = DataFolder::take(config.data_dir.as_path())?;
        Self::prepare_in(&folder, config)
    }

    /// [`prepare`](Self::prepare) for a program that has taken the folder of
    /// `config` already. If `folder` is another one, the home takes its own.
    ///
    /// # Errors
    /// Those of [`prepare`](Self::prepare).
    pub fn prepare_in(folder: &DataFolder, config: HomeConfig) -> Result<PreparedHome, HomeError> {
        let folder = if folder.path() == config.data_dir {
            folder.clone()
        } else {
            DataFolder::take(config.data_dir)?
        };
        let (mut names, stored) = HomeFile::open(folder.clone())?;
        let mut known = Known::from_stored(&stored).ok_or_else(|| names.damaged())?;
        names.says(known.to_stored());
        let abilities = AbilitiesFile::open(folder);
        known.take_up(abilities.says());
        // One thread, as Home Assistant has one event loop. What an adapter
        // does by itself runs where the adapter runs.
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("home")
            .enable_all()
            .build()
            .map_err(HomeError::NoThread)?;
        let tasks = runtime.handle().clone();
        let running = Arc::new(ReentrantMutex::new(Cell::new(true)));
        let bus: Arc<dyn EventBus> = Arc::new(HomeBus::new(tasks.clone(), running.clone()));
        let states = Arc::new(StateMachine::new(bus.clone()));
        let services = Arc::new(ServiceRegistry::new(bus.clone()));
        let engine = engine(&states, &services, &bus);
        Ok(PreparedHome(Self {
            inner: Arc::new(Inner {
                callers: Callers::on(&bus),
                bus,
                states,
                services,
                engine,
                rules: Mutex::default(),
                known: RwLock::new(known),
                adapters: Mutex::default(),
                running,
                tasks,
                is_told: AtomicBool::new(false),
                due_names: Due::after(SOON),
                due_abilities: Due::after(LATER),
                file_path: names.path().to_owned(),
                files: Mutex::new(Some(Files { names, abilities })),
                runtime: Mutex::new(Some(runtime)),
            }),
        }))
    }

    /// [`prepare`](Self::prepare) and [`PreparedHome::start`] in one, for a
    /// program that has nothing to start in between.
    ///
    /// # Errors
    /// Those of [`prepare`](Self::prepare).
    pub fn start(config: HomeConfig) -> Result<Self, HomeError> {
        Ok(Self::prepare(config)?.start())
    }

    /// Stop the home, and wait until it has stopped.
    ///
    /// Everything the home has started ends, wherever it is, and what has
    /// changed last is written. From then on every change is
    /// [`Refused::Stopped`]; what the home knew can still be read. Another home
    /// can start with the data folder.
    ///
    /// Rules for this moment (`trigger: homeassistant`, `event: shutdown`) come
    /// to their end first, for which the home waits five seconds at most, unless
    /// [`stop_automations`](Self::stop_automations) has seen to that. A
    /// second stop waits for the first and does nothing.
    ///
    /// Not to be called from a task of the home itself, a
    /// [`Control::command`](crate::Control::command) say: it would end that
    /// task as well, and wait for it.
    ///
    /// # Errors
    /// [`HomeError::NotSaved`]: the home has stopped, and what has changed last
    /// is not in the file.
    pub async fn stop(&self) -> Result<(), HomeError> {
        let inner = self.inner.clone();
        // It waits for the thread of the home and for the disk.
        let stopped = tokio::task::spawn_blocking(move || inner.stop()).await;
        stopped
            .map_err(io::Error::other)
            .and_then(std::convert::identity)
            .map_err(|reason| HomeError::NotSaved {
                path: self.inner.file_path.clone(),
                reason,
            })
    }

    /// The bus of the home: `state_changed` for every state, `call_service`
    /// for every call, `automation_triggered` for every automation that begins,
    /// `homeassistant_start` and `homeassistant_started` a moment after the
    /// start, `homeassistant_stop` before the stop,
    /// and whatever the parts of the program tell each other.
    ///
    /// A listener runs on the thread and inside the call that fires the event,
    /// and everybody else who wants to change something in the home waits for
    /// it. So it must not wait for anything itself. What takes longer it starts
    /// with `tokio::spawn`: that runs in the home and ends with it.
    #[must_use]
    pub fn bus(&self) -> &Arc<dyn EventBus> {
        &self.inner.bus
    }

    /// The clock the home goes by: what time it is there, and in which time
    /// zone.
    #[must_use]
    pub fn clock(&self) -> &Clock {
        self.inner.states.clock()
    }

    /// The states of all entities.
    #[must_use]
    pub fn states(&self) -> States<'_> {
        States(&self.inner)
    }

    /// The services of the home, as Home Assistant has them: `light.turn_on`,
    /// `cover.open_cover` and so on, and those that other crates offer
    /// ([`Home::add_service`]).
    ///
    /// A service that is for no entity can be registered here directly.
    ///
    /// ```no_run
    /// # async fn dark(home: &cave_home_hub::Home) -> Result<(), cave_home_hub::HassError> {
    /// let data = serde_json::json!({ "entity_id": "light.reading_lamp" });
    /// home.services().call("light", "turn_off", Some(data), None, false).await?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn services(&self) -> &Arc<ServiceRegistry> {
        &self.inner.services
    }

    /// Whether the home only watches: every service that would do more than
    /// answer is refused by [`ServiceRegistry::call`], and only the event of
    /// the call is sent. It is set before the start, with
    /// [`PreparedHome::only_watching`]; while the home runs, no function
    /// takes it back.
    #[must_use]
    pub fn only_watches(&self) -> bool {
        self.inner.services.only_watching()
    }

    /// What a script and a template need of the home to run in it.
    ///
    /// The states in it are there to be looked at: whoever has an entity
    /// reports its state ([`report`](Self::report)).
    #[must_use]
    pub fn script_context(&self) -> ScriptContext {
        let Inner {
            states,
            services,
            bus,
            ..
        } = &*self.inner;
        let scenes = Arc::new(SceneRegistry::new());
        ScriptContext::new(states.clone(), services.clone(), bus.clone(), scenes)
    }

    /// What the home does by itself.
    #[must_use]
    pub fn automations(&self) -> Automations<'_> {
        Automations(&self.inner)
    }

    /// The entities the home knows, with their names and rooms.
    #[must_use]
    pub fn entities(&self) -> Entities<'_> {
        Entities(&self.inner)
    }

    /// The devices the home knows, with their names and rooms.
    #[must_use]
    pub fn devices(&self) -> Devices<'_> {
        Devices(&self.inner)
    }

    /// The rooms of the home, which Home Assistant calls areas.
    #[must_use]
    pub fn areas(&self) -> Areas<'_> {
        Areas(&self.inner)
    }

    /// The file with the names and rooms of the home. It is there as soon as
    /// the home knows something.
    #[must_use]
    pub fn file_path(&self) -> &Path {
        &self.inner.file_path
    }
}

impl fmt::Debug for Home {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Home")
            .field("file_path", &self.inner.file_path)
            .finish_non_exhaustive()
    }
}

/// The engine of a home. It has no scenes: those of the engine write states
/// instead of asking devices (ADR-035).
fn engine(
    states: &Arc<StateMachine>,
    services: &Arc<ServiceRegistry>,
    bus: &Arc<dyn EventBus>,
) -> AutomationEngine {
    let scenes = Arc::new(SceneRegistry::new());
    AutomationEngine::new(states.clone(), services.clone(), bus.clone(), scenes)
        .with_entity_ids(entity_of)
}

/// The entity that stands for `automation`, by the id it would have in Home
/// Assistant. The engine numbers those that would get the same.
fn entity_of(automation: &AutomationConfig) -> String {
    let id = &automation.id;
    let name = automation.alias.as_ref().unwrap_or(id);
    format!("automation.{}", object_id(name, "automation", id))
}

impl PreparedHome {
    /// Have the home go by `clock` instead of that of the computer: in another
    /// time zone, or in a test by one that the test turns
    /// ([`TestClock`](crate::TestClock)).
    ///
    /// ```no_run
    /// use cave_home_hub::{Clock, Home, HomeConfig};
    ///
    /// # fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// let config = HomeConfig { data_dir: "/var/lib/cave-home".into() };
    /// let clock = Clock::system().in_zone("Europe/Istanbul")?;
    /// let home = Home::prepare(config)?.with_clock(clock).start();
    /// # Ok(())
    /// # }
    /// ```
    pub fn with_clock(mut self, clock: Clock) -> Self {
        // Nobody else has the home yet, and nothing in it has happened.
        if let Some(inner) = Arc::get_mut(&mut self.0.inner) {
            inner.states = Arc::new(StateMachine::with_clock(inner.bus.clone(), clock));
            inner.engine = engine(&inner.states, &inner.services, &inner.bus);
        }
        self
    }

    /// Have the home only watch: from the start, every service that would do
    /// more than answer is refused by [`ServiceRegistry::call`] — nothing is
    /// carried out, and the event of each call says `only_watched`. A service
    /// that only answers still answers.
    ///
    /// As [`with_clock`](Self::with_clock), this is for before the start:
    /// while the home runs there is no function that takes the switch back.
    #[must_use = "the home has not been started"]
    pub fn only_watching(self) -> Self {
        // The switch is on the registry, where every call goes through.
        self.0.inner.services.watch_only();
        self
    }

    /// Start the home. The entities it knows are not available until their
    /// adapters add them again.
    #[must_use = "a home that nobody holds ends"]
    pub fn start(self) -> Home {
        let Self(home) = self;
        services::register(&home.inner.services, &Arc::downgrade(&home.inner));
        home.inner.show_known();
        let is_due = home
            .inner
            .files
            .lock()
            .as_ref()
            .is_some_and(|files| files.names.is_due());
        if is_due {
            home.inner.due_names.has_changed();
        }
        if let Some(runtime) = home.inner.runtime.lock().as_ref() {
            for (due, which) in [
                (&home.inner.due_names, Which::Names),
                (&home.inner.due_abilities, Which::Abilities),
            ] {
                let inner = Arc::downgrade(&home.inner);
                runtime.spawn(due.clone().keep(move || save(inner.clone(), which)));
            }
            home.inner.serve_rules(runtime);
        }
        home
    }
}

/// Write what `home` knows into the file that is meant, unless the home is gone.
/// It is held only for that.
async fn save(home: Weak<Inner>, which: Which) -> io::Result<()> {
    let Some(home) = home.upgrade() else {
        return Ok(());
    };
    // There is no answer when the home stops meanwhile, which saves by itself.
    let saved = tokio::task::spawn_blocking(move || home.save(which)).await;
    saved.unwrap_or(Ok(()))
}

impl Inner {
    /// Wait for the turn to change something in the home, and have it for as
    /// long as the guard lives.
    ///
    /// Changes are made one after the other, each together with what its
    /// listeners do. So the listeners hear of them in the order in which they
    /// were made, and nothing changes between a look at a state and the next
    /// one that depends on it. A listener has the turn of whoever fired the
    /// event, because it runs on the same thread.
    ///
    /// # Errors
    /// [`Refused::Stopped`]: nothing changes any more.
    pub fn turn(&self) -> Result<ReentrantMutexGuard<'_, Cell<bool>>, Refused> {
        let running = self.running.lock();
        if running.get() {
            Ok(running)
        } else {
            Err(Refused::Stopped)
        }
    }

    /// Say that a name, a room or an entity may have changed. What an entity can
    /// do goes with it.
    pub fn has_changed(&self) {
        self.due_names.has_changed();
        self.due_abilities.has_changed();
    }

    /// Write the file that is meant, if it does not say what the home knows.
    fn save(&self, which: Which) -> io::Result<()> {
        let mut place = self.files.lock();
        place
            .as_mut()
            .map_or(Ok(()), |files| files.save(which, &self.known))
    }

    /// See [`Home::stop`]. The error is that of the last write.
    fn stop(&self) -> io::Result<()> {
        // Held to the end: whoever comes second waits here.
        let mut place = self.runtime.lock();
        let Some(runtime) = place.take() else {
            return Ok(());
        };
        runtime.block_on(self.tell_the_stop());
        // The change that is being made comes to its end first.
        self.running.lock().set(false);
        let rules = std::mem::take(&mut *self.rules.lock());
        drop(rules);
        self.callers.end();
        runtime.shutdown_timeout(PATIENCE);
        let saved = [Which::Names, Which::Abilities].map(|which| self.save(which));
        *self.files.lock() = None;
        // An adapter may hold the home, which holds the way to its devices. It is
        // code of the adapter that ends here, and nobody knows how long it takes.
        let adapters = std::mem::take(&mut *self.adapters.lock());
        drop(adapters);
        drop(place);
        saved.into_iter().collect()
    }
}

/// A home that was not stopped: its tasks end all the same.
impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.get_mut().take() {
            runtime.shutdown_background();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Due, Home, HomeConfig};
    use crate::{Attributes, NewEntity};
    use serde_json::json;
    use std::error::Error;
    use std::fs;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// What a device can do waits for a minute, and not for the stop: many a hub
    /// ends with a power cut.
    #[test]
    fn what_a_device_can_do_is_written_without_a_stop() -> Result<(), Box<dyn Error>> {
        let name = format!("cave-home-hub-home-{}", std::process::id());
        let data_dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&data_dir);
        let config = HomeConfig {
            data_dir: data_dir.clone(),
        };
        let mut prepared = Home::prepare(config)?;
        // Nobody waits for a minute in a test.
        let inner = Arc::get_mut(&mut prepared.0.inner).ok_or("somebody else has it")?;
        inner.due_abilities = Due::after(Duration::from_millis(1));
        let home = prepared.start();
        let lamp = NewEntity {
            platform: "test".to_owned(),
            unique_id: "1".to_owned(),
            domain: "light".to_owned(),
            name: "Lamp".to_owned(),
            device: None,
        };
        let lamp = home.add(lamp, None)?;
        let path = data_dir.join("what-devices-can-do.json");
        for effect in ["Candle", "Sea"] {
            let can = [("effect_list".to_owned(), json!([effect]))];
            lamp.report("on", Attributes::from(can))?;
            let begun = Instant::now();
            while !fs::read_to_string(&path).is_ok_and(|text| text.contains(effect)) {
                assert!(begun.elapsed() < Duration::from_secs(30), "{effect}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        drop((lamp, home));
        fs::remove_dir_all(&data_dir)?;
        Ok(())
    }
}
