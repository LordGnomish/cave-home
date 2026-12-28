// SPDX-License-Identifier: Apache-2.0
//! The adapter from its start to its stop, and the services it brings along.

use super::config::{Address, OpenSprinklerConfig, Pace};
use super::durations::{Durations, LONGEST};
use super::keeper::Keeper;
use super::orders::{LONGEST_DELAY, Order, Target, whole};
use super::shown::Ways;
use super::words::{Language, Trouble};
use super::{LOG, PLATFORM};
use cave_home_hub::feature::valve;
use cave_home_hub::service::{Asked, EntityService, Fields, ServiceHandle, Whom};
use cave_home_hub::{ControlError, Home, Refused};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// Why the adapter has not started.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StartError {
    #[error("there is nothing the garden could run on")]
    NoRuntime,
    /// The home does not take its services.
    #[error(transparent)]
    Refused(#[from] Refused),
}

/// How things are with a controller the hub was told about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerStatus {
    pub address: Address,
    /// What the household calls the garden, as soon as that is known.
    pub name: Option<String>,
    /// What is the matter with it, `None` if nothing is, or if it has not
    /// answered yet since the start.
    pub trouble: Option<Trouble>,
}

/// What everybody shares who looks after a controller.
pub struct Shared {
    pub home: Home,
    pub language: Language,
    pub pace: Pace,
    pub durations: Durations,
    pub ways: Arc<Ways>,
    /// Who looks after which controller, by the id of that.
    pub places: Mutex<HashMap<String, usize>>,
    /// Whoever waits for a change of one is told.
    statuses: watch::Sender<Vec<ControllerStatus>>,
}

impl Shared {
    pub fn has_name(&self, place: usize, name: String) {
        self.changes(place, |status| status.name = Some(name));
    }

    pub fn has_trouble(&self, place: usize, trouble: Option<Trouble>) {
        self.changes(place, |status| status.trouble = trouble);
    }

    fn changes(&self, place: usize, change: impl FnOnce(&mut ControllerStatus)) {
        self.statuses.send_if_modified(|statuses| {
            let Some(status) = statuses.get_mut(place) else {
                return false;
            };
            let before = status.clone();
            change(status);
            *status != before
        });
    }
}

/// The controllers of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
pub struct OpenSprinkler {
    stop: watch::Sender<()>,
    running: Vec<JoinHandle<()>>,
    shared: Arc<Shared>,
    services: Vec<ServiceHandle>,
}

impl OpenSprinkler {
    /// Look after the controllers in `config` and keep `home` up to date until
    /// it is stopped. It does not wait for them. One that is named twice counts
    /// once.
    ///
    /// It runs on the tokio runtime this is called on.
    ///
    /// # Errors
    /// There is no such runtime, or the home has stopped.
    pub fn start(config: OpenSprinklerConfig, home: &Home) -> Result<Self, StartError> {
        let runtime = Handle::try_current().map_err(|_| StartError::NoRuntime)?;
        let mut controllers = Vec::new();
        for controller in config.controllers {
            let is_known = |known: &super::ControllerSettings| known.address == controller.address;
            if !controllers.iter().any(is_known) {
                controllers.push(controller);
            }
        }
        let statuses = controllers.iter().map(|controller| ControllerStatus {
            address: controller.address.clone(),
            name: None,
            trouble: None,
        });
        let shared = Arc::new(Shared {
            home: home.clone(),
            language: config.language,
            pace: config.pace,
            durations: Durations::open(config.memory),
            ways: Arc::default(),
            places: Mutex::default(),
            statuses: watch::Sender::new(statuses.collect()),
        });
        let services = services(home, &shared.ways)?;
        let (stop, stopped) = watch::channel(());
        let controllers = controllers.into_iter().enumerate();
        let running = controllers.map(|(place, controller)| {
            let keeper = Keeper::new(shared.clone(), place, controller);
            runtime.spawn(keeper.run(stopped.clone()))
        });
        Ok(Self {
            stop,
            running: running.collect(),
            shared,
            services,
        })
    }

    /// How things are with the controllers, in the order in which the hub was
    /// told about them.
    #[must_use]
    pub fn controllers(&self) -> Vec<ControllerStatus> {
        self.shared.statuses.borrow().clone()
    }

    /// Wait until every controller is in the home or something is the matter with
    /// it, but not longer than `at_most`. After that, what follows the start finds
    /// everything that there is.
    pub async fn settled(&self, at_most: Duration) {
        let mut statuses = self.shared.statuses.subscribe();
        let is_settled = |statuses: &Vec<ControllerStatus>| {
            let mut statuses = statuses.iter();
            statuses.all(|one| one.name.is_some() || one.trouble.is_some())
        };
        // Neither answer changes anything: the controllers come when they come.
        let _ = timeout(at_most, statuses.wait_for(is_settled)).await;
    }

    /// Stop looking after the controllers, and wait until nothing of it runs any
    /// more. The gardens stay in the home and are not available. Water that runs
    /// goes on until its time is over: the controller sees to that.
    pub async fn stop(self) {
        drop(self.services);
        // Nobody hears it if all have ended already.
        let _ = self.stop.send(());
        for one in self.running {
            if let Err(error) = one.await {
                tracing::error!(
                    target: LOG,
                    "a part of the garden has ended: {error} — start your home again"
                );
            }
        }
    }
}

impl std::fmt::Debug for OpenSprinkler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenSprinkler")
            .field("controllers", &self.controllers())
            .finish_non_exhaustive()
    }
}

/// `opensprinkler.run_station`, `stop_all`, `set_rain_delay` and `pause`.
fn services(home: &Home, ways: &Arc<Ways>) -> Result<Vec<ServiceHandle>, Refused> {
    type Read<T> = fn(Fields<'_>) -> Result<T, String>;
    let garden = Whom::Platform {
        platform: PLATFORM,
        domain: "switch",
    };
    let stations = Whom::Platform {
        platform: PLATFORM,
        domain: "valve",
    };
    let minutes: Read<f64> = |fields| {
        let field = fields.need("minutes")?;
        field.number_in(1.0..=f64::from(LONGEST))
    };
    let run = EntityService::new(PLATFORM, "run_station", stations, minutes)
        .takes(&["minutes"])
        .needs(&[valve::OPEN]);
    let stop = EntityService::new(PLATFORM, "stop_all", garden, |_| Ok(()));
    let hours: Read<f64> = |fields| {
        let field = fields.need("hours")?;
        field.number_in(0.0..=f64::from(LONGEST_DELAY))
    };
    let delay = EntityService::new(PLATFORM, "set_rain_delay", garden, hours).takes(&["hours"]);
    let minutes: Read<f64> = |fields| {
        let field = fields.need("minutes")?;
        field.number_in(0.0..=f64::from(LONGEST))
    };
    let pause = EntityService::new(PLATFORM, "pause", garden, minutes).takes(&["minutes"]);
    Ok(vec![
        offer(home, ways, run, |target, minutes| match target {
            Target::Station(station) => Some(Order::Run(*station, seconds(minutes))),
            _ => None,
        })?,
        offer(home, ways, stop, |target, ()| {
            matches!(target, Target::Garden { .. }).then_some(Order::StopAll)
        })?,
        offer(home, ways, delay, |target, hours| {
            let order = Order::RainDelay(whole(hours, LONGEST_DELAY));
            matches!(target, Target::Garden { .. }).then_some(order)
        })?,
        offer(home, ways, pause, |target, minutes| {
            let order = Order::Pause(seconds(minutes));
            (*target == Target::Garden { can_pause: true }).then_some(order)
        })?,
    ])
}

/// So many minutes in seconds.
fn seconds(minutes: f64) -> u32 {
    whole(minutes * 60.0, u16::MAX).into()
}

/// Offer `service`. What it asks of an entity is an order for what that is for,
/// or `None` if it cannot do it.
fn offer<T: Clone + Send + Sync + 'static>(
    home: &Home,
    ways: &Arc<Ways>,
    service: EntityService<T>,
    order: fn(&Target, T) -> Option<Order>,
) -> Result<ServiceHandle, Refused> {
    let ways = ways.clone();
    home.add_service(service, move |asked: Asked, wanted| {
        let entity = &asked.entity;
        let domain = entity.id.split('.').next().unwrap_or_default();
        let key = (domain.to_owned(), entity.unique_id.clone());
        let way = ways.lock().get(&key).cloned();
        async move {
            let way = way.ok_or(ControlError::NotSupported)?;
            let order = order(&way.target, wanted).ok_or(ControlError::NotSupported)?;
            way.ask(order).await?;
            Ok(None)
        }
    })
}
