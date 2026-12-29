// SPDX-License-Identifier: Apache-2.0
//! Matter devices in the running home.
//!
//! Somebody types the code from the box of a lamp, and the lamp is in the home
//! ([`Matter::add`]). From then on its entities follow what it says, and what
//! the home wants of it reaches it, over the network of the house and without
//! anybody on the internet.
//!
//! ```no_run
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_matter::home::{Matter, MatterConfig};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let folder = "/var/lib/cave-home";
//! let home = Home::start(HomeConfig { data_dir: folder.into() })?;
//! let matter = Matter::start(MatterConfig::new(folder), home.clone()).await?;
//! // Once for each device, with the digits from its box:
//! let lamp = matter.add("34970112332").await?;
//! println!("{} is in your home: {:?}", lamp.name, lamp.entities);
//! // From then on it is a lamp like any other:
//! let data = serde_json::json!({ "entity_id": "light.example_lamp", "brightness": 128 });
//! home.services().call("light", "turn_on", Some(data), None, false).await?;
//! // Who relies on something stops before it.
//! matter.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What the home gets
//!
//! What Home Assistant shows of such a device (`components/matter`,
//! Apache-2.0; `parity.manifest.toml` says in which release): the domains, classes, units, names and
//! unique ids are those of its integration.
//!
//! | the device has | in the home |
//! |---|---|
//! | on and off, a brightness, colours | `light`, or `switch` for a plug |
//! | power, voltage, current, energy | `sensor` in W, V, A and kWh |
//! | a button | `event`, whose state is the time of the last press |
//! | contact, movement, water, smoke | `binary_sensor` |
//! | temperature, humidity, light, battery, air, soil | `sensor` |
//! | a garage door, a gate, a roof window | `cover` |
//! | a blind, a lock, a thermostat | `cover`, `lock`, `climate` |
//! | others behind it (a bridge) | a device for each of them |
//!
//! The rest of what there is in Matter is in `parity.manifest.toml`.
//!
//! What somebody wants of a device goes by the services of the home:
//! `light.turn_on`, `cover.set_cover_position`, `lock.unlock`,
//! `climate.set_temperature`.
//!
//! # The key of the home
//!
//! The first start makes a key and writes it to
//! [`matter-home.json`](crate::store::FILE_NAME) in the data folder. Only the
//! user cave-home runs as can read that file. **It belongs into the backup of
//! the hub: if it is lost, every Matter device has to be reset and added
//! again**, because nobody else can show the devices that he is their home.
//!
//! # Makers nobody knows
//!
//! A device proves with a certificate who has made it. The list of the makers
//! is a service on the internet, which the hub does not ask. If the
//! certificates of their authorities are in the folder `matter-makers` in the
//! data folder (`.der` or `.pem`), the hub compares with them. Otherwise the
//! device is taken, and [`NewDevice::warning`] says that nobody here knows its
//! maker. A device that contradicts itself is not taken.

mod closures;
mod keeper;
mod kinds;
mod member;
mod names;
mod picture;
mod states;
mod tell;
mod things;
mod words;

pub use things::PLATFORM;
pub use words::Language;

use crate::attestation::{Findings, Maker, Trusted};
use crate::codes::{NotACode, SetupCode};
use crate::commissioner::{Added, Hub, JoinError, sign};
use crate::discovery::Network;
use crate::error::MatterError;
use crate::link::Link;
use crate::store::{Known, Remembered, Store, StoreError};
use cave_home_hub::{Home, OwnEntity};
use keeper::Keeper;
use member::{Member, Request};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use things::Things;
use thiserror::Error;
use tokio::sync::{Mutex as Turn, RwLock, Semaphore, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::timeout;

const LOG: &str = "cave_home_matter";

/// The folder with the certificates of makers, in the data folder.
pub const MAKERS: &str = "matter-makers";

/// How many orders of the home wait while a device is busy.
const WAITING_ORDERS: usize = 16;
/// How many reports of a device wait to be read.
const WAITING_REPORTS: usize = 32;
/// How many devices are called at the same time.
const TURNS: usize = 8;
/// How long to wait until a new device has said how it is.
const INTRODUCTION: Duration = Duration::from_secs(60);
/// How long a stop waits for a device that is just being removed, and for one
/// that is being added. A program has little time to end in order.
const LAST_WORDS: Duration = Duration::from_secs(4);

/// The settings of the adapter.
#[derive(Debug, Clone)]
pub struct MatterConfig {
    /// The data folder, for the key of the home.
    pub data_dir: PathBuf,
    /// In which language the parts of a device are called.
    pub language: Language,
    /// Where devices are found, `None` for all networks of this computer.
    pub network: Option<Network>,
    /// Where the hub listens, `None` for a free port on all addresses. Devices
    /// answer to where they are called from, so nobody needs to know it.
    pub listen: Option<SocketAddr>,
    /// How long to look for a new device.
    pub patience: Duration,
}

impl MatterConfig {
    /// The usual settings, with the data folder `data_dir`.
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            language: Language::default(),
            network: None,
            listen: None,
            patience: Duration::from_secs(60),
        }
    }
}

/// Why nothing listens to the Matter devices. The sentences are for the person
/// at the hub.
#[derive(Debug, Error)]
pub enum StartError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(
        "the folder `{}` with the certificates of makers cannot be read ({reason}) — make it \
         readable for cave-home, or remove it",
        folder.display()
    )]
    Makers { folder: PathBuf, reason: io::Error },
    #[error(
        "your home network cannot be used for Matter devices ({0}) — check that this computer is \
         connected to it"
    )]
    Network(MatterError),
}

/// Why a device is not in the home. The sentences are for whoever typed the
/// code.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AddError {
    #[error(transparent)]
    Code(#[from] NotACode),
    #[error(transparent)]
    Join(#[from] JoinError),
    #[error("your home does not listen to its Matter devices any more")]
    Stopped,
}

/// Why a device was not removed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RemoveError {
    #[error("there is no Matter device with `{0}` in your home")]
    NotThere(String),
    #[error("your home does not listen to its Matter devices any more")]
    Stopped,
}

/// A Matter device of the home, with everything behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// What it is told by from all others, for as long as it is in the home.
    pub id: String,
    /// What it is called.
    pub name: String,
    /// The ids of its entities.
    pub entities: Vec<String>,
    /// Whether it can be reached at the moment.
    pub is_there: bool,
}

/// A device that has just come into the home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDevice {
    /// What it is told by from all others ([`Device::id`]).
    pub id: String,
    /// What it is called.
    pub name: String,
    /// The ids of its entities.
    pub entities: Vec<String>,
    /// Something whoever has added it is to know.
    pub warning: Option<String>,
}

/// How a device was removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removed {
    /// The device knows it, and can be added to another home.
    Everywhere,
    /// The device was not there to be told. It has to be reset before it can be
    /// added again.
    OnlyHere,
}

/// What the tasks of all devices share.
struct Shared {
    hub: Hub,
    keeper: Arc<Keeper>,
    turns: Semaphore,
}

/// The way to the task of a device.
struct Way {
    requests: mpsc::Sender<Request>,
    running: JoinHandle<()>,
}

/// The devices by their numbers.
type Ways = Mutex<BTreeMap<u64, Way>>;

/// The Matter devices of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
pub struct Matter {
    inner: Arc<Inner>,
    stop: watch::Sender<bool>,
    /// Writes down what is noted.
    keeping: JoinHandle<()>,
}

struct Inner {
    shared: Arc<Shared>,
    home: Home,
    language: Language,
    ways: Ways,
    /// One device is added at a time.
    adding: Turn<()>,
    /// Shared by all that are being removed.
    removing: RwLock<()>,
    stopped: watch::Receiver<bool>,
}

impl fmt::Debug for Matter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Matter").finish_non_exhaustive()
    }
}

impl Matter {
    /// Listen to the devices of `home`, and keep it up to date.
    ///
    /// It runs on the runtime this is called on. The devices that were in the
    /// home before are called at once, and show up as they answer.
    ///
    /// # Errors
    /// The key of the home or the network cannot be used.
    pub async fn start(config: MatterConfig, home: Home) -> Result<Self, StartError> {
        let store = Store::open(&config.data_dir)?;
        let folder = config.data_dir.join(MAKERS);
        let trusted = Trusted::from_folder(&folder)
            .map_err(|reason| StartError::Makers { folder, reason })?;
        let network = match config.network {
            Some(network) => network,
            None => Network::local().map_err(StartError::Network)?,
        };
        let opened = match config.listen {
            Some(address) => Link::open(address).await,
            None => Link::everywhere().await,
        };
        // Nobody calls us: a device answers, or reports in a session of ours.
        let (link, _calls) = opened.map_err(StartError::Network)?;
        let authority = store.authority().clone();
        let us = authority.hub().map_err(StoreError::NoKey)?;
        let names = store
            .devices()
            .iter()
            .map(|one| authority.instance(one.node));
        let names: Result<Vec<String>, _> = names.collect();
        network.keep_only(names.map_err(StoreError::NoKey)?);
        let hub = Hub {
            link,
            network,
            authority: Arc::new(authority),
            us: Arc::new(us),
            trusted: Arc::new(trusted),
            patience: config.patience,
        };
        let known = store.devices().to_vec();
        let (stop, stopped) = watch::channel(false);
        let keeper = Arc::new(Keeper::new(store));
        let keeping = tokio::spawn(keeper.clone().run(stopped.clone()));
        let inner = Arc::new(Inner {
            shared: Arc::new(Shared {
                hub,
                keeper,
                turns: Semaphore::new(TURNS),
            }),
            home,
            language: config.language,
            ways: Mutex::default(),
            adding: Turn::new(()),
            removing: RwLock::new(()),
            stopped,
        });
        for device in known {
            inner.look_after(device, None);
        }
        if !inner.left_over().is_empty() {
            tracing::warn!(
                target: LOG,
                "your home has a new key for its Matter devices, and some it knows have another \
                 one. If you have a saved copy of `{}`, stop your home, put it back, and start \
                 your home again; without one, reset each of these devices, remove it from your \
                 home, and add it again",
                crate::store::FILE_NAME
            );
        }
        Ok(Self {
            inner,
            stop,
            keeping,
        })
    }

    /// Add the device whose `code` somebody has typed: the digits from its box,
    /// or the text of the square code. The device has to be in the network of
    /// the home and to wait to be added.
    ///
    /// It is in the home when this returns. If nobody waits for that, it goes
    /// on all the same: a device is not left half added.
    ///
    /// # Errors
    /// It is not in the home, and as it was. With [`JoinError::Unsure`] nobody
    /// knows that, and the home keeps it among its [`devices`](Self::devices).
    pub async fn add(&self, code: &str) -> Result<NewDevice, AddError> {
        let code: SetupCode = code.parse()?;
        let inner = self.inner.clone();
        let adding = tokio::spawn(async move { inner.add(&code).await });
        adding.await.unwrap_or(Err(AddError::Stopped))
    }

    /// Remove the device that the entity `entity_id` belongs to, with
    /// everything it has, from the home, and tell it that it has none.
    /// [`device_of`](Self::device_of) says what goes with it.
    ///
    /// Like [`add`](Self::add), it goes on if nobody waits.
    ///
    /// # Errors
    /// There is no such device.
    pub async fn remove(&self, entity_id: &str) -> Result<Removed, RemoveError> {
        let node = self.inner.node_of(entity_id);
        self.remove_node(node, entity_id).await
    }

    /// The same for the device with this [`id`](Device::id), which may have
    /// nothing to show.
    ///
    /// # Errors
    /// There is no such device.
    pub async fn remove_device(&self, id: &str) -> Result<Removed, RemoveError> {
        let node = u64::from_str_radix(id, 16).ok();
        self.remove_node(node, id).await
    }

    async fn remove_node(&self, node: Option<u64>, name: &str) -> Result<Removed, RemoveError> {
        let not_there = || RemoveError::NotThere(name.to_owned());
        let node = node.ok_or_else(not_there)?;
        let way = self.inner.ways.lock().remove(&node);
        let way = way.ok_or_else(not_there)?;
        let inner = self.inner.clone();
        let removing = tokio::spawn(async move {
            let _busy = inner.removing.read().await;
            inner.remove(node, way).await
        });
        removing.await.unwrap_or(Err(RemoveError::Stopped))
    }

    /// Whether a device is being added at the moment. The next one waits.
    #[must_use]
    pub fn is_adding(&self) -> bool {
        self.inner.adding.try_lock().is_err()
    }

    /// What the home still has of devices that belong to a key from before, by
    /// the names in a rule. Nobody can reach them any more.
    #[must_use]
    pub fn left_over(&self) -> Vec<String> {
        names_of(&self.inner.left_over())
    }

    /// All that is [left over](Self::left_over) of the device that `entity_id`
    /// belonged to: behind a bridge that can be forty lamps. `None` if it is
    /// nothing of that kind.
    #[must_use]
    pub fn left_over_with(&self, entity_id: &str) -> Option<Vec<String>> {
        Some(names_of(&self.inner.left_over_with(entity_id)?))
    }

    /// Remove [what is left over](Self::left_over_with) of the device that
    /// `entity_id` belonged to. Returns what that was, `None` if it is nothing
    /// of that kind.
    #[must_use = "it can be that nothing was removed"]
    pub fn forget_left_over(&self, entity_id: &str) -> Option<Vec<String>> {
        let left = self.inner.left_over_with(entity_id)?;
        let gone = names_of(&left);
        for own in left {
            // Somebody else has removed it meanwhile, or the home has stopped.
            let _ = own.forget();
        }
        Some(gone)
    }

    /// All Matter devices of the home, also those that cannot be reached.
    pub async fn devices(&self) -> Vec<Device> {
        let nodes: Vec<u64> = self.inner.ways.lock().keys().copied().collect();
        let mut devices = Vec::new();
        for node in nodes {
            let described = self.inner.describe(node).await;
            devices.extend(described.map(|(device, _)| device));
        }
        devices
    }

    /// The device that the entity `entity_id` belongs to: for a lamp behind a
    /// bridge, that is the bridge with all of its lamps.
    pub async fn device_of(&self, entity_id: &str) -> Option<Device> {
        let described = self.inner.describe(self.inner.node_of(entity_id)?).await;
        described.map(|(device, _)| device)
    }

    /// Stop listening, and wait until nothing of it runs any more, for less
    /// than ten seconds. The devices stay in the home and are `unavailable`.
    pub async fn stop(mut self) {
        // One that is being removed can hear that before the end.
        let removed = timeout(LAST_WORDS, self.inner.removing.write()).await;
        drop(removed);
        // Nobody hears it if they have ended already.
        let _ = self.stop.send(true);
        // Now it is gone without having heard it.
        drop(self.inner.removing.write().await);
        // One that is being added is in the home or not, and nothing between. It
        // gives up by itself if this is too soon.
        let _turn = timeout(LAST_WORDS, self.inner.adding.lock()).await;
        let ways = std::mem::take(&mut *self.inner.ways.lock());
        for (_, way) in ways {
            if let Err(error) = way.running.await {
                tracing::error!(target: LOG, "a Matter device ended: {error} — start your home again");
            }
        }
        // What is being written is on the disk before the end.
        let _ = (&mut self.keeping).await;
        self.inner.shared.keeper.catch_up().await;
    }
}

/// One that is only dropped: its tasks end all the same.
impl Drop for Matter {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

/// What whoever adds a device is to know about it (ADR-007: in plain words).
const NOTHING_TO_SHOW: &str = "the device belongs to your home now, but your home can show \
                               nothing of it, because it does not know this kind of device yet";

/// The same about a device that takes its time, a large bridge for example.
const NOTHING_YET: &str = "the device belongs to your home now, and is still busy. Its lamps, \
                           switches and sensors show up by themselves, in some minutes at the latest";

/// The same if it has no `entities`, and `is_ready` or not.
const fn nothing_warning(entities: &[String], is_ready: bool) -> Option<&'static str> {
    match (entities, is_ready) {
        ([], true) => Some(NOTHING_TO_SHOW),
        ([], false) => Some(NOTHING_YET),
        _ => None,
    }
}

/// The same about who has made it.
const fn maker_warning(findings: Findings) -> Option<&'static str> {
    match findings.maker {
        Maker::Known => None,
        Maker::Test => Some(
            "this device says of itself that it is only a test device, and not one from a shop. It \
             works all the same",
        ),
        Maker::Unknown => Some(
            "your hub does not know who has made this device, so it cannot say whether it is \
             genuine. If you have bought it from somebody you trust, there is nothing to do: it \
             works all the same",
        ),
    }
}

/// What is remembered of a device that has just been added.
const fn known(added: &Added) -> Known {
    Known {
        node: added.node,
        maker: added.maker,
        product: added.product,
        address: Some(added.address),
        last_event: None,
        last_session: Some(Remembered {
            id: added.resumption.id,
            secret: added.resumption.secret,
        }),
    }
}

/// What `all` are called in a rule.
fn names_of(all: &[OwnEntity]) -> Vec<String> {
    let mut ids: Vec<String> = all.iter().filter_map(OwnEntity::id).collect();
    ids.sort_unstable();
    ids
}

/// What the device is called in the network that the entity with this unique id
/// belongs to: its home and its number there.
fn member_in(unique_id: &str) -> Option<&str> {
    let (end, _) = unique_id.match_indices('-').nth(1)?;
    unique_id.get(..end)
}

/// How a device is written down that has this number.
fn id(node: u64) -> String {
    format!("{node:016X}")
}

impl Inner {
    async fn add(&self, code: &SetupCode) -> Result<NewDevice, AddError> {
        let _turn = self.adding.lock().await;
        let hub = &self.shared.hub;
        let mut stopped = self.stopped.clone();
        let session = tokio::select! {
            biased;
            _ = stopped.wait_for(|stopped| *stopped) => return Err(AddError::Stopped),
            session = hub.open(code) => session?,
        };
        let (calls, called) = mpsc::channel(WAITING_REPORTS);
        let nearly = hub.prepare(session, calls).await?;
        let node = nearly.added.node;
        // Before the last step, so that no device belongs to a home that does
        // not know it.
        if let Err(error) = self.shared.keeper.put(known(&nearly.added)).await {
            nearly.stop().await;
            self.forget(node).await;
            return Err(JoinError::NotSaved(error.to_string()).into());
        }
        let added = match hub.finish(nearly).await {
            Ok(added) => added,
            Err(unfinished) => {
                if unfinished.may_belong {
                    let known = self.shared.keeper.get(node);
                    known.map(|known| self.look_after(known, None));
                } else {
                    self.forget(node).await;
                }
                return Err(unfinished.error.into());
            }
        };
        let known = known(&added);
        let session = added.session;
        let signed = session.clone();
        tokio::spawn(async move { sign(&signed).await });
        let ready = self.look_after(known, Some((session, called)));
        // It belongs to the home already. If it takes longer than this to say
        // how it is, it shows up later.
        let has_come = matches!(timeout(INTRODUCTION, ready).await, Ok(Ok(())));
        let (device, is_busy) = self.describe(node).await.unwrap_or_else(|| {
            let device = Device {
                id: id(node),
                name: String::new(),
                entities: Vec::new(),
                is_there: false,
            };
            (device, true)
        });
        let is_ready = has_come && !is_busy;
        let warnings = [
            maker_warning(added.findings),
            nothing_warning(&device.entities, is_ready),
        ];
        let warnings: Vec<_> = warnings.into_iter().flatten().collect();
        for warning in &warnings {
            tracing::warn!(target: LOG, "{warning}");
        }
        Ok(NewDevice {
            id: device.id,
            name: device.name,
            entities: device.entities,
            warning: (!warnings.is_empty()).then(|| warnings.join(". Also, ")),
        })
    }

    async fn forget(&self, node: u64) {
        if let Ok(instance) = self.shared.hub.authority.instance(node) {
            self.shared.hub.network.let_go(&instance);
        }
        if let Err(error) = self.shared.keeper.forget(node).await {
            tracing::error!(target: LOG, "{error}");
        }
    }

    /// The entities of devices that have another key than the home.
    fn left_over(&self) -> Vec<OwnEntity> {
        let mut all = self.home.own_entities(things::PLATFORM);
        let authority = &self.shared.hub.authority;
        // Also one that is being removed at the moment, and is still told so.
        let nodes = self.shared.keeper.nodes().into_iter();
        let names = nodes.filter_map(|node| authority.instance(node).ok());
        let names: Vec<String> = names.collect();
        all.retain(|own| {
            let device = member_in(own.unique_id());
            device.is_some_and(|device| !names.iter().any(|name| name == device))
        });
        all
    }

    /// Those of them that belong to the same device as `entity_id`, if that is
    /// one of them.
    fn left_over_with(&self, entity_id: &str) -> Option<Vec<OwnEntity>> {
        let mut left = self.left_over();
        let is_it = |own: &&OwnEntity| own.id().as_deref() == Some(entity_id);
        let device = member_in(left.iter().find(is_it)?.unique_id())?.to_owned();
        left.retain(|own| member_in(own.unique_id()) == Some(&device));
        Some(left)
    }

    /// The device the entity `entity_id` belongs to.
    fn node_of(&self, entity_id: &str) -> Option<u64> {
        // One that has not been there since the start has no task that knows
        // its entities. The home does.
        let entity = self.home.entities().get(entity_id)?;
        let is_ours = entity.platform == things::PLATFORM;
        let node = entity.unique_id.split('-').nth(1).filter(|_| is_ours)?;
        u64::from_str_radix(node, 16).ok()
    }

    async fn remove(&self, node: u64, way: Way) -> Result<Removed, RemoveError> {
        let (answer, answered) = oneshot::channel();
        let request = way.requests.send(Request::Leave(answer)).await;
        request.map_err(|_| RemoveError::Stopped)?;
        // If it ends before the device has said something, the device may have
        // left the home, and somebody wants it gone.
        let has_heard = answered.await.unwrap_or(false);
        let _ = way.running.await;
        self.forget(node).await;
        Ok(if has_heard {
            Removed::Everywhere
        } else {
            Removed::OnlyHere
        })
    }

    /// Have a task for the device `known`. Resolves when the home has it.
    fn look_after(
        &self,
        known: Known,
        first: Option<(crate::link::Session, mpsc::Receiver<crate::link::Exchange>)>,
    ) -> oneshot::Receiver<()> {
        let (orders, waiting) = mpsc::channel(WAITING_ORDERS);
        let (requests, asked) = mpsc::channel(1);
        let (ready, is_ready) = oneshot::channel();
        let node = known.node;
        let instance = self.shared.hub.authority.instance(node).unwrap_or_default();
        let things = Things::new(self.home.clone(), self.language, instance.clone(), orders);
        let member = Member {
            shared: self.shared.clone(),
            known,
            instance,
            things,
            orders: waiting,
            requests: asked,
            stop: self.stopped.clone(),
            is_leaving: false,
            ready: Some(ready),
        };
        let way = Way {
            requests,
            running: tokio::spawn(member.run(first)),
        };
        self.ways.lock().insert(node, way);
        is_ready
    }

    /// Ask the task of the device `node` what it looks after, and whether there is
    /// something the device could not say yet.
    async fn describe(&self, node: u64) -> Option<(Device, bool)> {
        let requests = self.ways.lock().get(&node)?.requests.clone();
        let (answer, answered) = oneshot::channel();
        requests.send(Request::Describe(answer)).await.ok()?;
        answered.await.ok()
    }
}
