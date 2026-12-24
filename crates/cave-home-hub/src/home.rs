// SPDX-License-Identifier: Apache-2.0
//! The home from its start to its stop.

use crate::abilities::AbilitiesFile;
use crate::automations::Automations;
use crate::bus::HomeBus;
use crate::entity::Adapter;
use crate::known::{Known, object_id};
use crate::saving::until_saved;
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
use tokio::sync::Notify;

/// How long a change waits for the next one before it is written: a new
/// device brings several at once.
const SOON: Duration = Duration::from_secs(1);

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
/// as well, and does not save what has changed last.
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
    /// Told when something may have to be written.
    changed: Arc<Notify>,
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

impl Files {
    /// Have what is `known` in them. The error is that of the names and rooms:
    /// the home does well without the other one.
    fn save(&mut self, known: &RwLock<Known>) -> io::Result<()> {
        let (names, abilities) = {
            let known = known.read();
            (known.to_stored(), known.able())
        };
        let saved = self.names.save(names);
        self.abilities.save(abilities);
        saved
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
                changed: Arc::default(),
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
            home.inner.changed.notify_one();
        }
        let (inner, changed) = (Arc::downgrade(&home.inner), home.inner.changed.clone());
        if let Some(runtime) = home.inner.runtime.lock().as_ref() {
            runtime.spawn(keep(inner, changed));
            home.inner.serve_rules(runtime);
        }
        home
    }
}

/// Write what has changed soon after it has, for as long as the home is there.
async fn keep(home: Weak<Inner>, changed: Arc<Notify>) {
    loop {
        changed.notified().await;
        tokio::time::sleep(SOON).await;
        until_saved(|| save(home.clone())).await;
    }
}

/// Write what `home` knows, unless it is gone. It is held only for that.
async fn save(home: Weak<Inner>) -> io::Result<()> {
    let Some(home) = home.upgrade() else {
        return Ok(());
    };
    // There is no answer when the home stops meanwhile, which saves by itself.
    let saved = tokio::task::spawn_blocking(move || home.save()).await;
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

    /// Say that something the file holds may have changed.
    pub fn has_changed(&self) {
        self.changed.notify_one();
    }

    /// Write what the home knows, if it is not in its files already.
    fn save(&self) -> io::Result<()> {
        let mut place = self.files.lock();
        place
            .as_mut()
            .map_or(Ok(()), |files| files.save(&self.known))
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
        runtime.shutdown_timeout(PATIENCE);
        // An adapter may hold the home, which holds the way to its devices.
        let adapters = std::mem::take(&mut *self.adapters.lock());
        drop(adapters);
        let saved = self.save();
        *self.files.lock() = None;
        drop(place);
        saved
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
