// SPDX-License-Identifier: Apache-2.0
//! The way from the home to a device.
//!
//! What the home asks for goes to the task of the device, which knows how the
//! device is and has the connection, and the answer comes back. A device that
//! is not there is known here, so nobody waits for it.

use super::entities::ThingKey;
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// How many commands wait while the device is busy. Whoever has another one
/// waits until there is room.
const WAITING: usize = 16;

fn gone() -> ControlError {
    ControlError::Unreachable("it is not connected to your home".to_owned())
}

fn asleep() -> ControlError {
    ControlError::Unreachable("it is asleep and wakes up by itself".to_owned())
}

/// Something the home wants of one of the things a device can do.
pub struct Order {
    pub key: ThingKey,
    pub command: Command,
    /// Whoever wants it waits here.
    answer: oneshot::Sender<Result<(), ControlError>>,
}

impl Order {
    /// Whether nobody waits for the answer any more. A garage that opens after
    /// somebody has given up would do so for no reason that can be seen.
    pub fn is_given_up(&self) -> bool {
        self.answer.is_closed()
    }

    pub fn answer(self, answer: Result<(), ControlError>) {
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

    async fn ask(&self, key: ThingKey, command: Command) -> Result<(), ControlError> {
        let orders = match &*self.0.lock() {
            Reach::Gone => return Err(gone()),
            Reach::Asleep => return Err(asleep()),
            Reach::Connected(orders) => orders.clone(),
        };
        let (answer, answered) = oneshot::channel();
        let order = Order {
            key,
            command,
            answer,
        };
        orders.send(order).await.map_err(|_| gone())?;
        // The connection may end with the order in it.
        answered.await.unwrap_or_else(|_| Err(gone()))
    }
}

/// The way to one thing a device can do.
#[derive(Clone)]
pub struct Way {
    pub key: ThingKey,
    pub line: Arc<Line>,
}

impl Control for Way {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(self.line.ask(self.key, command))
    }
}
