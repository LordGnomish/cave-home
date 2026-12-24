// SPDX-License-Identifier: Apache-2.0
//! `ESPHome` devices in the home.
//!
//! The hub connects to each device, asks who it is and what it can do, and
//! from then on hears of every change and tells the device what the home wants
//! of it. How a device becomes entities is as in Home Assistant
//! (`components/esphome`), how the two speak as in `aioesphomeapi`.
//!
//! ```no_run
//! use cave_home_esphome::adapter::{DeviceConfig, Esphome};
//! use cave_home_hub::{Home, HomeConfig};
//!
//! # async fn run(key_of_the_garage: &str) -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let mut garage = DeviceConfig::new("garage.example.com");
//! garage.key = Some(key_of_the_garage.parse()?);
//! let esphome = Esphome::start(vec![garage], home.clone())?;
//! // … the garage is in `home.states()` a moment later. From then on:
//! let data = serde_json::json!({ "entity_id": "cover.garage_door" });
//! home.services().call("cover", "open_cover", Some(data), None, false).await?;
//! esphome.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What the home gets
//!
//! | | |
//! |---|---|
//! | entities | `sensor` (numbers and texts), `binary_sensor`, `switch`, `light`, `cover`, `lock`, `climate`, `fan`, `button`, `number`, `select`, `valve`, `text`, `date`, `time`, `datetime`, `event`, `update`, `water_heater`, `alarm_control_panel`, `media_player`. What the setup of the device has as disabled by default is left out. |
//! | platform, unique id | `esphome`, and `<MAC address>-<kind>-<object id>`: `00:00:5E:00:53:21-cover-door`. That stays when the device gets another address in the network. |
//! | name | that of the device and that of the thing: `Garage Door`, and from it the entity id `cover.garage_door` |
//! | device | connection `mac`, identifier `esphome` with the MAC address; the devices behind it, each with its number |
//!
//! A device that is set up anew is what it is now: what it does not do any more
//! is removed from the home when it has introduced itself again.
//!
//! # States
//!
//! Only the device says how it is. A command changes nothing until the device
//! says what it has done; a button is the exception, whose state is when it was
//! pressed last. Something that changes all the time is shown once a second.
//! Everything else a hub does at the device is seen here as well, because the
//! device tells all who are connected.
//!
//! A device that is gone is `unavailable`. A device that sleeps most of the
//! time and has said that it goes to sleep keeps its states. After a start of the
//! hub such a device is `unavailable` until it has been awake once: how it was is
//! not remembered, only that it sleeps ([`Esphome::start_in`]).
//!
//! The state of a text that is a password is `unknown`, because a state is on
//! the page and in the history.
//!
//! # The connection
//!
//! A device with a key is spoken to with that key and never without: a device
//! at that address that wants to go on in the clear is left alone. So is
//! another device than the one that has been there before, by its MAC address,
//! until the hub starts again, or longer if the hub remembers it
//! ([`Esphome::start_in`]). Two devices of this home can swap their
//! addresses, though, unless their settings name them or have a password for
//! them. A password goes out when the device has said who it is.
//!
//! After 20 seconds of quiet a device is asked whether it is there, and 90
//! seconds later it is given up. After an attempt that failed the hub waits 2,
//! 3, 6, 10, 19, 34 and then 60 seconds, and 60 at once when a person has to do
//! something first, enter another key say. The log has one sentence then, with
//! the address of the device and with nothing that is secret.
//!
//! # Services
//!
//! The services of the hub ask every kind that can be asked for something. The
//! adapter has none of its own.
//!
//! # What is not here
//!
//! Finding devices in the network, and the time zone when a device asks for the
//! time. The rest is in `parity.manifest.toml`.

mod channel;
mod claims;
mod device;
mod entities;
mod key;
mod line;
mod mac;
mod place;
mod session;
mod trouble;

pub use channel::LONGEST_MESSAGE;
pub use claims::FILE_NAME;
pub use key::{Key, NoKey, Password};
pub use mac::{MacAddress, NoMacAddress};
pub use session::MAX_THINGS;

use cave_home_hub::Home;
use claims::Claims;
use device::{Device, Network};
use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

/// The name of this device family in the home.
const PLATFORM: &str = "esphome";
/// Where the sentences for the log go.
const TARGET: &str = "cave_home_esphome";

/// The port of the native API on every device that does not say another one.
pub const DEFAULT_PORT: u16 = 6053;

/// Where a device is, and what there is to know about it before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceConfig {
    /// Its name in the network or its address.
    pub host: String,
    pub port: u16,
    /// The key in its settings, if it has one.
    pub key: Option<Key>,
    /// The password in its settings, which devices since 2026.1.0 do not have.
    pub password: Option<Password>,
    /// The name it has given itself (`esphome: name:`). If this is set, a
    /// device with another name is left alone.
    pub name: Option<String>,
    /// If this is set, every other device is left alone. Without it the device
    /// that answers first is the one, until the hub starts again, or longer if
    /// the hub remembers it ([`Esphome::start_in`]).
    pub mac: Option<MacAddress>,
    /// The MAC address of the device that this one stands in for, because that
    /// one is broken say. Its entities keep their ids, their names and their
    /// rooms for as long as this is set. It counts only together with
    /// [`mac`](Self::mac), so that no other device is taken for it.
    pub replaces: Option<MacAddress>,
    /// Whether its locks are in the home. They have not been tried with what a
    /// real one says (ADR-016), so somebody has to ask for them. As long as nobody
    /// has said anything, those stay that the home has from before.
    pub locks: Option<bool>,
}

impl DeviceConfig {
    /// The device at `host`, about which nothing else is known.
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port: DEFAULT_PORT,
            key: None,
            password: None,
            name: None,
            mac: None,
            replaces: None,
            locks: None,
        }
    }

    /// The device that this one stands in for, if it is known which one this is.
    fn stands_in_for(&self) -> Option<MacAddress> {
        self.mac.and(self.replaces)
    }
}

/// Why the adapter does not start. The sentences are for the person at the
/// hub.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StartError {
    #[error("one of your ESPHome devices has no address; enter the one its settings show")]
    NoHost,
    #[error("the ESPHome device at `{0}` is there twice; remove one of the two")]
    Twice(String),
    /// It was not called on a runtime of tokio.
    #[error("the ESPHome devices cannot be reached from here")]
    NoRuntime,
}

/// The `ESPHome` devices of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
pub struct Esphome {
    /// The tasks end when this is gone.
    stop: watch::Sender<()>,
    running: JoinHandle<()>,
}

impl Esphome {
    /// Connect to `devices` and keep `home` up to date until it is stopped.
    ///
    /// It runs on the runtime this is called on, and does not wait for the
    /// devices.
    ///
    /// # Errors
    /// See [`StartError`]. Nothing has been started then.
    pub fn start(devices: Vec<DeviceConfig>, home: Home) -> Result<Self, StartError> {
        Self::begin(devices, home, None)
    }

    /// The same, and remember in `folder` which device was reached where, and
    /// whether it had a key ([`FILE_NAME`]). Another device at one of the
    /// addresses is none that belongs there then, also after a start.
    ///
    /// # Errors
    /// Those of [`start`](Self::start).
    pub fn start_in(
        folder: &Path,
        devices: Vec<DeviceConfig>,
        home: Home,
    ) -> Result<Self, StartError> {
        Self::begin(devices, home, Some(folder))
    }

    fn begin(
        mut devices: Vec<DeviceConfig>,
        home: Home,
        folder: Option<&Path>,
    ) -> Result<Self, StartError> {
        let runtime = Handle::try_current().map_err(|_| StartError::NoRuntime)?;
        let mut places = BTreeSet::new();
        for device in &mut devices {
            device.host = device.host.trim().to_owned();
            if device.host.is_empty() {
                return Err(StartError::NoHost);
            }
            if !places.insert((device.host.to_lowercase(), device.port)) {
                return Err(StartError::Twice(device.host.clone()));
            }
        }
        let (stop, stopped) = watch::channel(());
        let claims = Arc::new(Claims::of(&devices, folder));
        let devices = devices.into_iter().enumerate();
        let devices = devices.map(move |(number, config)| {
            let network = Network {
                host: config.host.clone(),
                port: config.port,
            };
            Device::new(number, config, network, home.clone(), claims.clone())
        });
        let mut tasks = JoinSet::new();
        for device in devices {
            tasks.spawn_on(device.run(stopped.clone()), &runtime);
        }
        let running = runtime.spawn(async move {
            while let Some(ended) = tasks.join_next().await {
                if let Err(error) = ended {
                    tracing::error!(
                        target: TARGET,
                        "an ESPHome device ended: {error} — start your home again"
                    );
                }
            }
        });
        Ok(Self { stop, running })
    }

    /// Leave the devices, and wait until nothing of the adapter runs any more.
    /// The devices stay in the home and are `unavailable`.
    pub async fn stop(self) {
        let Self { stop, running } = self;
        drop(stop);
        if let Err(error) = running.await {
            tracing::error!(
                target: TARGET,
                "the ESPHome devices ended: {error} — start your home again"
            );
        }
    }
}

impl fmt::Debug for Esphome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Esphome").finish_non_exhaustive()
    }
}
