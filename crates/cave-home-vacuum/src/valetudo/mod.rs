// SPDX-License-Identifier: Apache-2.0
//! Robot vacuums with Valetudo in the home.

mod broker;
mod control;
mod facts;
mod http;
mod link;
mod map;
mod news;
mod order;
mod picture;
mod robots;
mod services;
mod status;
mod view;
mod wire;
mod words;

#[cfg(test)]
mod tests;

pub use http::{Address, NoAddress, SignIn};
pub use picture::LARGEST as LARGEST_PICTURE;
pub use services::RoomNames;
pub use status::Status;

use crate::label::Lang;
use broker::Broker;
use cave_home_hub::service::ServiceHandle;
use cave_home_hub::{Home, Refused};
use cave_home_mqtt::runtime::LocalClient;
use control::Reached;
use http::Http;
use link::{Link, Pace};
use news::{News, WayId};
use robots::{PLATFORM, Robots};
use status::Statuses;
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;
use thiserror::Error;
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};

/// How many robots a home can have, and how many addresses it tries.
pub const MOST_ROBOTS: usize = 32;

/// How much news waits while the home is busy.
const WAITING_NEWS: usize = 32;

/// The settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VacuumConfig {
    /// The robots that are reached at their addresses. Those on the broker are
    /// found by themselves.
    pub robots: Vec<RobotConfig>,
    /// Below which topic the robots are on the broker, if somebody has changed
    /// it there.
    pub topic: String,
    /// Which rooms of the robots belong to a room of the home, where they are
    /// not called the same.
    pub rooms: RoomNames,
    /// The language of names and sentences.
    pub language: Lang,
}

impl Default for VacuumConfig {
    fn default() -> Self {
        Self {
            robots: Vec::new(),
            topic: "valetudo".to_owned(),
            rooms: RoomNames::new(),
            language: Lang::En,
        }
    }
}

/// A robot at its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RobotConfig {
    pub address: Address,
    /// If its page asks for a name and a password.
    pub sign_in: Option<SignIn>,
}

/// Why the robots do not start.
#[derive(Debug, Error)]
pub enum VacuumError {
    #[error("your home has room for {MOST_ROBOTS} robot vacuums")]
    TooMany,
    #[error("`{0}` is no topic that robot vacuums can be found below")]
    Topic(String),
    #[error(transparent)]
    Refused(#[from] Refused),
    #[error("this computer cannot connect to your robot vacuums ({0})")]
    Connect(#[from] reqwest::Error),
}

/// The robot vacuums of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// and its robots then stay in the home as they were last.
#[derive(Debug)]
pub struct Vacuums {
    home: Home,
    reached: Arc<Reached>,
    statuses: Arc<Statuses>,
    news: mpsc::Sender<News>,
    /// Dropped to end the task.
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
    services: Vec<ServiceHandle>,
}

impl std::fmt::Debug for Reached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reached").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Statuses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.list()).finish()
    }
}

impl Vacuums {
    /// Bring the robots into `home`: those in `config`, and with a client of the
    /// household's `broker` those that talk to that.
    ///
    /// It does not wait for any of them. To be called in a tokio runtime.
    ///
    /// # Errors
    /// The settings cannot be used, or the home has stopped.
    pub fn start(
        config: VacuumConfig,
        home: &Home,
        broker: Option<LocalClient>,
    ) -> Result<Self, VacuumError> {
        Self::start_at(config, home, broker, Pace::default())
    }

    fn start_at(
        config: VacuumConfig,
        home: &Home,
        broker: Option<LocalClient>,
        pace: Pace,
    ) -> Result<Self, VacuumError> {
        if config.robots.len() > MOST_ROBOTS {
            return Err(VacuumError::TooMany);
        }
        let is_topic = |topic: &str| topic.split('/').all(|word| !word.is_empty());
        if !is_topic(&config.topic) || config.topic.contains(['+', '#', '\0']) {
            return Err(VacuumError::Topic(config.topic));
        }
        let addresses = config.robots.iter().map(|robot| &robot.address);
        let statuses = Arc::new(Statuses::new(addresses));
        let reached = Arc::<Reached>::default();
        let services = services::offer(home, &reached, config.rooms)?;
        let (news, waiting) = mpsc::channel(WAITING_NEWS);
        let mut hub = Hub {
            robots: Robots::new(home.clone(), reached.clone(), config.language),
            pace,
            news: news.clone(),
            links: BTreeMap::new(),
            next: 0,
            heard_at: BTreeMap::new(),
            tasks: JoinSet::new(),
        };
        for robot in config.robots {
            hub.link(robot, Some(statuses.clone()), None)?;
        }
        if let Some(client) = broker {
            let broker = Broker::new(&config.topic);
            let news = news.clone();
            hub.tasks.spawn(async move {
                broker.run(client, pace, news).await;
                None
            });
        }
        let (stop, stopped) = oneshot::channel();
        Ok(Self {
            home: home.clone(),
            reached,
            statuses,
            news,
            stop: Some(stop),
            task: Some(tokio::spawn(hub.run(waiting, stopped))),
            services,
        })
    }

    /// How things are with the robots in the settings, by their addresses.
    #[must_use]
    pub fn statuses(&self) -> Vec<(String, Status)> {
        self.statuses.list()
    }

    /// Somebody has found a robot at `address`. If it is one the home knows, it
    /// has moved there; otherwise it is a new one. An address where nobody
    /// answers is forgotten after some time.
    ///
    /// It gets no password: only a person can say that an address is to have
    /// that.
    pub async fn found(&self, address: Address) {
        // Nobody hears it when the home has stopped.
        let _ = self.news.send(News::Found(address)).await;
    }

    /// A picture of the map of the robot `entity_id`, as SVG with at most
    /// [`LARGEST_PICTURE`] bytes: the rooms with their names, its way, its dock
    /// and where it is. It is drawn when this is called.
    ///
    /// `None` if it is no robot of these, is not there, or has no map.
    #[must_use]
    pub fn picture(&self, entity_id: &str) -> Option<String> {
        let entity = self.home.entities().get(entity_id)?;
        let is_robot = entity.platform == PLATFORM && entity.domain == "vacuum";
        let reach = is_robot.then(|| self.reached.get(&entity.unique_id).ok())??;
        picture::draw(&*reach.map?)
    }

    /// Let go of the robots, and wait until nothing of it runs any more. They
    /// stay in the home and are `unavailable`.
    pub async fn stop(mut self) {
        self.services.clear();
        drop(self.stop.take());
        if let Some(task) = self.task.take() {
            if let Err(error) = task.await {
                tracing::error!(target: "cave_home_vacuum", "the robot vacuums ended: {error}");
            }
        }
    }
}

impl Drop for Vacuums {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// The task that has everything.
struct Hub {
    robots: Robots,
    pace: Pace,
    news: mpsc::Sender<News>,
    /// What wakes the connection to an address.
    links: BTreeMap<String, Arc<Notify>>,
    next: usize,
    /// The addresses that a robot on the broker has said last, by its topic.
    heard_at: BTreeMap<String, Vec<IpAddr>>,
    /// Every connection. They end with this. One to an address that was a
    /// mistake ends by itself, and says which.
    tasks: JoinSet<Option<String>>,
}

impl Hub {
    async fn run(mut self, mut waiting: mpsc::Receiver<News>, mut stopped: oneshot::Receiver<()>) {
        loop {
            let news = tokio::select! {
                biased;
                _ = &mut stopped => break,
                Some(ended) = self.tasks.join_next() => {
                    if let Ok(Some(address)) = ended {
                        self.links.remove(&address);
                    }
                    continue;
                }
                Some(news) = waiting.recv() => news,
            };
            let done = match news {
                News::Heard { id, way, facts } => {
                    self.look_for(&id, facts.as_deref());
                    self.robots.hear(&id, way, facts.map(|facts| *facts))
                }
                News::Found(address) => {
                    self.found(address, None);
                    Ok(())
                }
            };
            if done.is_err() {
                // The home has stopped.
                break;
            }
        }
        self.tasks.shutdown().await;
        self.robots.leave();
    }

    /// Connect to the robot at an address, again and again.
    fn link(
        &mut self,
        robot: RobotConfig,
        statuses: Option<Arc<Statuses>>,
        expected: Option<String>,
    ) -> Result<(), reqwest::Error> {
        let address = robot.address.to_string();
        if self.links.contains_key(&address) {
            return Ok(());
        }
        let http = Http::new(robot.address, robot.sign_in, self.pace.limits)?;
        let news = self.news.clone();
        let link = Link::new(self.next, http, self.pace, news, statuses, expected);
        self.next += 1;
        self.links.insert(address.clone(), link.wake.clone());
        self.tasks.spawn(async move {
            link.run().await;
            Some(address)
        });
        Ok(())
    }

    fn found(&mut self, address: Address, expected: Option<String>) {
        if let Some(wake) = self.links.get(&address.to_string()) {
            wake.notify_one();
            return;
        }
        if self.links.len() >= MOST_ROBOTS {
            return;
        }
        let robot = RobotConfig {
            address,
            sign_in: None,
        };
        if let Err(error) = self.link(robot, None, expected) {
            tracing::debug!(target: "cave_home_vacuum", "{error}");
        }
    }

    /// A robot on the broker says at which addresses it is as well. There it has
    /// more to say, and whoever asks it for something hears whether it has
    /// worked.
    fn look_for(&mut self, id: &WayId, facts: Option<&facts::Facts>) {
        let WayId::Broker(topic) = id else {
            return;
        };
        let Some(facts) = facts else {
            self.heard_at.remove(topic);
            return;
        };
        let before = self.heard_at.insert(topic.clone(), facts.addresses.clone());
        if before.as_ref() == Some(&facts.addresses) || self.robots.has_address(topic) {
            return;
        }
        let near = facts.addresses.iter().filter(|address| is_near(**address));
        let near: Vec<Address> = near
            .filter_map(|address| Address::of(*address, self.pace.port))
            .collect();
        for address in near {
            self.found(address, Some(topic.clone()));
        }
    }
}

/// Whether an address is one of a home network. A robot has no other.
const fn is_near(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => address.is_private() || address.is_loopback(),
        IpAddr::V6(address) => address.is_unique_local() || address.is_loopback(),
    }
}
