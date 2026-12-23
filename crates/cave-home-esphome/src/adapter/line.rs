// SPDX-License-Identifier: Apache-2.0
//! The way from the home to a device.
//!
//! What the home wants goes to the task of the device, which knows how the
//! device is and has the connection, and the answer comes back. A device that
//! is not there is known here, so nobody waits for it.

use super::entities::ThingKey;
use super::wish::Wish;
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::Arc;
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};

/// How many wishes wait while the device is busy. Whoever has another one
/// waits until there is room.
const WAITING: usize = 16;

/// Why a wish has not been passed on to its device.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Refusal {
    #[error("the device cannot do that")]
    NotSupported,
    /// The device can do it, but not with this value.
    #[error("{0}")]
    Invalid(String),
    #[error("the device cannot be reached: {0}")]
    Unreachable(&'static str),
}

const GONE: Refusal = Refusal::Unreachable("it is not connected to your home");
const ASLEEP: Refusal = Refusal::Unreachable("it is asleep and wakes up by itself");

/// Something the home wants of one of the things a device can do.
pub struct Order {
    pub key: ThingKey,
    pub wish: Wish,
    /// Whoever wants it waits here.
    answer: oneshot::Sender<Result<(), Refusal>>,
}

impl Order {
    /// Whether nobody waits for the answer any more. A garage that opens after
    /// somebody has given up would do so for no reason that can be seen.
    pub fn is_given_up(&self) -> bool {
        self.answer.is_closed()
    }

    pub fn answer(self, answer: Result<(), Refusal>) {
        // Nobody may be waiting any more.
        let _ = self.answer.send(answer);
    }
}

/// How a device can be reached at the moment.
#[derive(Default)]
enum Reach {
    #[default]
    Gone,
    /// It has said that it goes, and it sleeps most of the time.
    Asleep,
    Connected(mpsc::Sender<Order>),
}

/// The way to one device.
#[derive(Default)]
pub struct Line(Mutex<Reach>);

impl Line {
    /// The device is there. Its orders arrive at what this returns.
    pub fn connect(&self) -> mpsc::Receiver<Order> {
        let (orders, waiting) = mpsc::channel(WAITING);
        *self.0.lock() = Reach::Connected(orders);
        waiting
    }

    pub fn hang_up(&self, is_asleep: bool) {
        *self.0.lock() = if is_asleep {
            Reach::Asleep
        } else {
            Reach::Gone
        };
    }

    /// Whether the device is there as far as the home can tell. One that is
    /// asleep is.
    pub fn is_available(&self) -> bool {
        !matches!(*self.0.lock(), Reach::Gone)
    }

    async fn ask(&self, key: ThingKey, wish: Wish) -> Result<(), Refusal> {
        let orders = match &*self.0.lock() {
            Reach::Gone => return Err(GONE),
            Reach::Asleep => return Err(ASLEEP),
            Reach::Connected(orders) => orders.clone(),
        };
        let (answer, answered) = oneshot::channel();
        let order = Order { key, wish, answer };
        orders.send(order).await.map_err(|_| GONE)?;
        // The connection may end with the order in it.
        answered.await.unwrap_or(Err(GONE))
    }
}

/// The way to one thing a device can do.
#[derive(Clone)]
pub struct Way {
    pub key: ThingKey,
    pub line: Arc<Line>,
}

impl Way {
    pub async fn ask(&self, wish: Wish) -> Result<(), Refusal> {
        self.line.ask(self.key, wish).await
    }
}

impl Control for Way {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            // The home may learn more commands than these two. It is told then
            // that they are not possible here yet.
            let wish = if let Command::TurnOn { brightness, .. } = command {
                Wish::TurnOn { brightness }
            } else if matches!(command, Command::TurnOff) {
                Wish::TurnOff
            } else {
                return Err(ControlError::NotSupported);
            };
            self.ask(wish).await.map_err(|refusal| match refusal {
                Refusal::Unreachable(why) => ControlError::Unreachable(why.to_owned()),
                Refusal::NotSupported | Refusal::Invalid(_) => ControlError::NotSupported,
            })
        })
    }
}

/// The things that the services of this adapter can ask for something, by
/// their entity ids.
#[derive(Default)]
pub struct Directory(Mutex<BTreeMap<String, Way>>);

impl Directory {
    pub fn insert(&self, entity_id: String, way: Way) {
        self.0.lock().insert(entity_id, way);
    }

    pub fn remove(&self, entity_id: &str) {
        self.0.lock().remove(entity_id);
    }

    pub fn get(&self, entity_id: &str) -> Option<Way> {
        self.0.lock().get(entity_id).cloned()
    }

    /// The ids of all of `domain`, in the order of the alphabet.
    pub fn of(&self, domain: &str) -> Vec<String> {
        let is_one = |id: &&String| id.split_once('.').is_some_and(|(of, _)| of == domain);
        self.0.lock().keys().filter(is_one).cloned().collect()
    }
}
