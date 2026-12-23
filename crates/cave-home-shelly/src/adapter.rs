// SPDX-License-Identifier: Apache-2.0
//! The adapter from its start to its stop.

use crate::doors::{self, Ear};
use crate::keeper::Keeper;
use crate::places::Places;
use crate::{Address, LOG, Language, Pace, ShellyConfig, ShellyDevice, Trouble};
use cave_home_hub::Home;
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// Why the adapter has not started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("there is nothing the Shelly devices could run on")]
pub struct NoRuntime;

/// How things are with a device the hub was told about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceStatus {
    pub address: Address,
    /// The name of the device, as soon as it is known.
    pub name: Option<String>,
    /// What is the matter with it, `None` if nothing is, or if it has not
    /// answered yet since the start.
    pub trouble: Option<Trouble>,
}

/// What everybody shares who looks after a device.
pub struct Shared {
    pub home: Home,
    pub language: Language,
    pub pace: Pace,
    pub places: Places,
    pub ear: Option<Ear>,
    /// At which door of the hub battery sensors call.
    pub visitors: Option<u16>,
    pub statuses: Mutex<BTreeMap<usize, DeviceStatus>>,
}

/// The Shelly devices of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
pub struct Shelly {
    stop: watch::Sender<()>,
    /// One task for each device the hub was told about, and one for each door.
    running: Vec<JoinHandle<()>>,
    shared: Arc<Shared>,
    visitors: Option<SocketAddr>,
}

impl Shelly {
    /// Look after the devices in `config` and keep `home` up to date until it
    /// is stopped. It does not wait for them: a device without power comes
    /// into the home when it has some.
    ///
    /// It runs on the tokio runtime this is called on. A door that is taken by
    /// another program is left closed, and the log says so.
    ///
    /// # Errors
    /// There is no such runtime.
    pub fn start(config: ShellyConfig, home: &Home) -> Result<Self, NoRuntime> {
        let runtime = Handle::try_current().map_err(|_| NoRuntime)?;
        let (stop, stopped) = watch::channel(());
        let ear = config.changes.as_ref().and_then(|changes| {
            let ear = Ear::open(changes);
            ear.inspect_err(|error| {
                tracing::warn!(
                    target: LOG,
                    "older Shelly devices are asked for their state: another program listens at {} \
                     already ({error})",
                    changes.listen
                );
            })
            .ok()
        });
        let listener = config.visitors.and_then(|address| {
            let listener = doors::listener(address);
            listener
                .inspect_err(|error| {
                    tracing::warn!(
                        target: LOG,
                        "battery sensors by Shelly do not find your home: another program listens \
                         at {address} already ({error})"
                    );
                })
                .ok()
        });
        let visitors = listener.as_ref().and_then(|door| door.local_addr().ok());
        let shared = Arc::new(Shared {
            home: home.clone(),
            language: config.language,
            pace: config.pace,
            places: Places::default(),
            ear,
            visitors: visitors.map(|address| address.port()),
            statuses: Mutex::default(),
        });
        let mut running = Vec::new();
        if shared.ear.is_some() {
            let (shared, stopped) = (shared.clone(), stopped.clone());
            running.push(runtime.spawn(async move {
                if let Some(ear) = &shared.ear {
                    ear.listen(&shared, stopped).await;
                }
            }));
        }
        if let Some(listener) = listener {
            running.push(runtime.spawn(doors::receive(listener, shared.clone(), stopped.clone())));
        }
        let mut seen = HashSet::new();
        let devices = config.devices.into_iter();
        for device in devices.filter(|device: &ShellyDevice| seen.insert(device.address.clone())) {
            let keeper = Keeper::of(shared.clone(), device);
            running.push(runtime.spawn(keeper.run(stopped.clone())));
        }
        Ok(Self {
            stop,
            running,
            shared,
            visitors,
        })
    }

    /// How things are with the devices the hub was told about, in the order in
    /// which it was told.
    #[must_use]
    pub fn devices(&self) -> Vec<DeviceStatus> {
        self.shared.statuses.lock().values().cloned().collect()
    }

    /// Where battery sensors find the hub, `None` if they do not.
    #[must_use]
    pub const fn visitors_at(&self) -> Option<SocketAddr> {
        self.visitors
    }

    /// Where devices of the first generation tell of changes, `None` if they
    /// cannot.
    #[must_use]
    pub fn changes_at(&self) -> Option<SocketAddr> {
        self.shared.ear.as_ref()?.address()
    }

    /// Stop looking after the devices, and wait until nothing of it runs any
    /// more. They stay in the home and are not available.
    ///
    /// If the home has been stopped before, it has ended by itself or ends now.
    pub async fn stop(self) {
        // Nobody hears it if all have ended already.
        let _ = self.stop.send(());
        for one in self.running {
            if let Err(error) = one.await {
                tracing::error!(target: LOG, "a part of the Shelly devices has ended: {error}");
            }
        }
    }
}

impl std::fmt::Debug for Shelly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shelly")
            .field("devices", &self.devices())
            .finish_non_exhaustive()
    }
}
