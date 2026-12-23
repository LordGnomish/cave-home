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
//! What Home Assistant shows of such a device, release 2026.5.2
//! (`components/matter`, Apache-2.0): the domains, classes, units, names and
//! unique ids are those of its integration.
//!
//! | the device has | in the home |
//! |---|---|
//! | on and off, a brightness, colours | `light`, or `switch` for a plug |
//! | power, voltage, current, energy | `sensor` in W, V, A and kWh |
//! | a button | `event`, whose state is the time of the last press |
//! | contact, movement, water, smoke | `binary_sensor` |
//! | temperature, humidity, light, battery, air | `sensor` |
//! | a blind, a lock, a thermostat | `cover`, `lock`, `climate` |
//! | others behind it (a bridge) | a device for each of them |
//!
//! The rest of what there is in Matter is in `parity.manifest.toml`.
//!
//! # Colours, blinds, locks and thermostats
//!
//! The services of the home know on, off and a brightness. For the rest there
//! is [`Matter::ask`], and for rules the services `matter.turn_on` (with
//! `hs_color`, `xy_color` or `color_temp_kelvin`), `matter.open_cover`,
//! `matter.close_cover`, `matter.stop_cover`, `matter.set_cover_position`,
//! `matter.set_cover_tilt_position`, `matter.lock`, `matter.unlock`,
//! `matter.open`, `matter.set_temperature` and `matter.set_hvac_mode`, with the
//! data that Home Assistant gives to the services of the same names.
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

mod kinds;
mod member;
mod picture;
mod services;
mod states;
mod things;
mod wish;
mod words;

pub use wish::{Color, Wish};
pub use words::Language;

use crate::attestation::{Findings, Maker, Trusted};
use crate::codes::{NotACode, SetupCode};
use crate::commissioner::{Added, Hub, JoinError};
use crate::discovery::Network;
use crate::error::MatterError;
use crate::link::Link;
use crate::store::{Known, Remembered, Store, StoreError};
use cave_home_hub::{ControlError, Home};
use member::{Found, Member, Order, Request};
use parking_lot::Mutex;
use services::Services;
use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use things::Things;
use thiserror::Error;
use tokio::sync::{Mutex as Turn, Semaphore, mpsc, oneshot, watch};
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
/// How long a new device has to say how it is.
const INTRODUCTION: Duration = Duration::from_secs(60);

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
}

/// Why a device was not removed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RemoveError {
    #[error("there is no Matter device with `{0}` in your home")]
    NotThere(String),
    #[error("your home does not listen to its Matter devices any more")]
    Stopped,
}

/// A device that has just come into the home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDevice {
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
    store: Mutex<Store>,
    turns: Semaphore,
}

/// The way to the task of a device.
struct Way {
    orders: mpsc::Sender<Order>,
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
    _services: Services,
}

struct Inner {
    shared: Arc<Shared>,
    home: Home,
    language: Language,
    ways: Ways,
    /// One device is added at a time.
    adding: Turn<()>,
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
        let inner = Arc::new(Inner {
            shared: Arc::new(Shared {
                hub,
                store: Mutex::new(store),
                turns: Semaphore::new(TURNS),
            }),
            home,
            language: config.language,
            ways: Mutex::default(),
            adding: Turn::new(()),
            stopped,
        });
        for device in known {
            inner.look_after(device, None);
        }
        let services = Services::register(&inner);
        Ok(Self {
            inner,
            stop,
            _services: services,
        })
    }

    /// Add the device whose `code` somebody has typed: the digits from its box,
    /// or the text of the square code. The device has to be in the network of
    /// the home and to wait to be added.
    ///
    /// It is in the home when this returns.
    ///
    /// # Errors
    /// It is not in the home, and as it was.
    pub async fn add(&self, code: &str) -> Result<NewDevice, AddError> {
        let code: SetupCode = code.parse()?;
        let inner = &self.inner;
        let _turn = inner.adding.lock().await;
        let (calls, called) = mpsc::channel(WAITING_REPORTS);
        let added = inner.shared.hub.add(&code, calls).await?;
        let warning = warning(added.findings);
        if let Some(warning) = &warning {
            tracing::warn!(target: LOG, "{warning}");
        }
        let Added {
            node,
            session,
            resumption,
            ..
        } = added;
        let known = Known {
            node,
            maker: added.maker,
            product: added.product,
            address: Some(added.address),
            last_event: None,
            last_session: Some(Remembered {
                id: resumption.id,
                secret: resumption.secret,
            }),
        };
        let saved = inner.shared.store.lock().put(known.clone());
        saved.map_err(|error| JoinError::NotSaved(error.to_string()))?;
        let ready = inner.look_after(known, Some((session, called)));
        // It belongs to the home already. If it takes longer than this to say
        // how it is, it shows up later.
        let _ = timeout(INTRODUCTION, ready).await;
        let (name, entities) = inner.names(node).await.unwrap_or_default();
        Ok(NewDevice {
            name,
            entities,
            warning,
        })
    }

    /// Remove the device that the entity `entity_id` belongs to, with
    /// everything it has, from the home, and tell it that it has none.
    ///
    /// # Errors
    /// There is no such device.
    pub async fn remove(&self, entity_id: &str) -> Result<Removed, RemoveError> {
        let not_there = || RemoveError::NotThere(entity_id.to_owned());
        let inner = &self.inner;
        // One that has not been there since the start has no task that knows
        // its entities. The home does.
        let entity = inner.home.entities().get(entity_id);
        let entity = entity.filter(|entity| entity.platform == things::PLATFORM);
        let unique_id = entity.ok_or_else(not_there)?.unique_id;
        let node = unique_id.split('-').nth(1);
        let node = node.and_then(|node| u64::from_str_radix(node, 16).ok());
        let node = node.ok_or_else(not_there)?;
        let way = inner.ways.lock().remove(&node).ok_or_else(not_there)?;
        let (answer, answered) = oneshot::channel();
        let request = Request::Leave(answer);
        way.requests
            .send(request)
            .await
            .map_err(|_| RemoveError::Stopped)?;
        let has_heard = answered.await.map_err(|_| RemoveError::Stopped)?;
        let _ = way.running.await;
        let forgotten = inner.shared.store.lock().forget(node);
        if let Err(error) = forgotten {
            tracing::error!(target: LOG, "{error}");
        }
        Ok(if has_heard {
            Removed::Everywhere
        } else {
            Removed::OnlyHere
        })
    }

    /// Have the device behind the entity `entity_id` do something. The state of
    /// the entity changes when the device says that it has.
    ///
    /// # Errors
    /// There is no such entity, it cannot do that, or it does not answer.
    pub async fn ask(&self, entity_id: &str, wish: Wish) -> Result<(), ControlError> {
        self.inner.ask(entity_id, wish).await
    }

    /// Stop listening, and wait until nothing of it runs any more. The devices
    /// stay in the home and are `unavailable`.
    pub async fn stop(self) {
        // Nobody hears it if they have ended already.
        let _ = self.stop.send(true);
        let ways = std::mem::take(&mut *self.inner.ways.lock());
        for (_, way) in ways {
            if let Err(error) = way.running.await {
                tracing::error!(target: LOG, "a Matter device ended: {error}");
            }
        }
    }
}

/// One that is only dropped: its tasks end all the same.
impl Drop for Matter {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

/// What whoever adds a device is to know about it (ADR-007: in plain words).
fn warning(findings: Findings) -> Option<String> {
    let text = match findings.maker {
        Maker::Known => return None,
        Maker::Test => {
            "this device says of itself that it is only a test device, and not one from a shop. It \
             works all the same"
        }
        Maker::Unknown => {
            "your hub does not know who has made this device, so it cannot say whether it is \
             genuine. If you have bought it from somebody you trust, there is nothing to do: it \
             works all the same"
        }
    };
    Some(text.to_owned())
}

impl Inner {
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
        let things = Things::new(
            self.home.clone(),
            self.language,
            instance.clone(),
            orders.clone(),
        );
        let member = Member {
            shared: self.shared.clone(),
            known,
            instance,
            things,
            orders: waiting,
            requests: asked,
            stop: self.stopped.clone(),
            ready: Some(ready),
        };
        let way = Way {
            orders,
            requests,
            running: tokio::spawn(member.run(first)),
        };
        self.ways.lock().insert(node, way);
        is_ready
    }

    /// Ask the task of the device `node`.
    async fn request<T>(
        &self,
        node: u64,
        request: impl FnOnce(oneshot::Sender<T>) -> Request + Send,
    ) -> Option<T> {
        let requests = self.ways.lock().get(&node)?.requests.clone();
        let (answer, answered) = oneshot::channel();
        requests.send(request(answer)).await.ok()?;
        answered.await.ok()
    }

    async fn names(&self, node: u64) -> Option<(String, Vec<String>)> {
        self.request(node, Request::Names).await
    }

    /// The device the entity `id` belongs to, and how it is told something.
    async fn way(&self, id: &str) -> Option<(u64, Found)> {
        let nodes: Vec<u64> = self.ways.lock().keys().copied().collect();
        for node in nodes {
            let request = |answer| Request::Way(id.to_owned(), answer);
            if let Some(Some(found)) = self.request(node, request).await {
                return Some((node, found));
            }
        }
        None
    }

    async fn ask(&self, id: &str, wish: Wish) -> Result<(), ControlError> {
        let unknown = || ControlError::Unreachable("it is not in your home".to_owned());
        let (node, (endpoint, way)) = self.way(id).await.ok_or_else(unknown)?;
        let way = way.ok_or(ControlError::NotSupported)?;
        let orders = self.ways.lock().get(&node).map(|way| way.orders.clone());
        things::ask(&orders.ok_or_else(unknown)?, endpoint, way, wish).await
    }
}
