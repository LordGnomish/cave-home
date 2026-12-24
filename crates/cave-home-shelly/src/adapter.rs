// SPDX-License-Identifier: Apache-2.0
//! The adapter from its start to its stop.

use crate::doors::{self, Ear};
use crate::keeper::Keeper;
use crate::memory::Memory;
use crate::places::Places;
use crate::{Address, LOG, Language, Pace, ShellyConfig, ShellyDevice, Trouble};
use cave_home_hub::Home;
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashSet};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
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
    /// Its MAC address, as soon as it is known. With it in
    /// [`ShellyDevice::mac`], no other device is let in at this address.
    pub mac: Option<String>,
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
    /// The door of the hub at which battery sensors call.
    pub visitors: Option<SocketAddr>,
    pub memory: Option<Memory>,
    pub statuses: Mutex<BTreeMap<usize, DeviceStatus>>,
    /// The MAC addresses of those that have called and have not got in, as far
    /// as the log has named them.
    pub refused: Mutex<HashSet<String>>,
    /// The MAC addresses of the devices in the settings, as far as they are
    /// known. What the home has of them stays there.
    pub in_settings: Mutex<HashSet<String>>,
    /// How many entities of others the home has been asked to remember.
    pub remembered: AtomicUsize,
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
                    "older Shelly devices are asked for their state: {}",
                    why_shut(changes.listen, error)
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
                        "battery sensors by Shelly do not find your home: {}",
                        why_shut(address, error)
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
            visitors,
            memory: config.memory.map(Memory::open),
            statuses: Mutex::default(),
            refused: Mutex::default(),
            in_settings: Mutex::default(),
            remembered: AtomicUsize::default(),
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
        let kept = shared.memory.as_ref().map(Memory::all).unwrap_or_default();
        let (mut told, found): (Vec<_>, Vec<_>) =
            kept.into_iter().partition(|kept| kept.address.is_some());
        let mut seen = HashSet::new();
        let devices = config.devices.into_iter();
        for device in devices.filter(|device: &ShellyDevice| seen.insert(device.address.clone())) {
            let address = Some(device.address.to_string());
            let mut keeper = Keeper::of(shared.clone(), device);
            if let Some(place) = told.iter().position(|kept| kept.address == address) {
                keeper = keeper.with(told.swap_remove(place));
            }
            running.push(runtime.spawn(keeper.run(stopped.clone())));
        }
        // The others are not in the settings any more, or have moved: those
        // are known again when they say something.
        for kept in told {
            if let Some(memory) = &shared.memory {
                memory.forget(kept.known.mac());
            }
        }
        // Without a door they cannot come back.
        for kept in found.into_iter().filter(|_| visitors.is_some()) {
            let keeper = Keeper::of_known(shared.clone(), kept);
            running.push(runtime.spawn(keeper.run(stopped.clone())));
        }
        if shared.memory.is_some() {
            let shared = shared.clone();
            running.push(runtime.spawn(async move {
                if let Some(memory) = &shared.memory {
                    memory.write(stopped).await;
                }
            }));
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
        if let Some(memory) = &self.shared.memory {
            memory.save().await;
        }
    }
}

/// Why the hub does not listen at `address`, and what to do about it.
fn why_shut(address: SocketAddr, error: &io::Error) -> String {
    if error.kind() == io::ErrorKind::AddrInUse {
        format!("another program listens at {address} already — stop it, and start your home again")
    } else {
        format!("nobody can listen at {address} ({error})")
    }
}

impl std::fmt::Debug for Shelly {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shelly")
            .field("devices", &self.devices())
            .finish_non_exhaustive()
    }
}
