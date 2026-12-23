// SPDX-License-Identifier: Apache-2.0
//! The way from the home to an output of a device.
//!
//! What the home wants goes to the task of the adapter, which knows where the
//! device is reached now, and the answer comes back. So whoever wants
//! something of a lamp needs to know nothing about topics, and nothing is left
//! behind when the adapter ends: there is nobody then who takes an order.

use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, Publisher};
use cave_home_tasmota::{MacAddress, Outgoing, Output};
use tokio::sync::{mpsc, oneshot};

/// Something the home wants of an output.
pub struct Order {
    pub address: MacAddress,
    pub output: Output,
    pub command: Command,
    /// Whoever wants it waits here.
    answer: oneshot::Sender<Result<(), ControlError>>,
}

impl Order {
    /// Whether nobody waits for the answer any more. A lamp that goes on after
    /// somebody has given up would do so for no reason that can be seen.
    pub fn is_given_up(&self) -> bool {
        self.answer.is_closed()
    }

    pub fn answer(self, answer: Result<(), ControlError>) {
        // Nobody may be waiting any more.
        let _ = self.answer.send(answer);
    }
}

/// The [`Control`] of one output.
pub struct Outlet {
    pub address: MacAddress,
    pub output: Output,
    pub orders: mpsc::Sender<Order>,
}

impl Control for Outlet {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let ended = || ControlError::Unreachable("your home does not listen to it".to_owned());
        Box::pin(async move {
            let (answer, answered) = oneshot::channel();
            let order = Order {
                address: self.address,
                output: self.output,
                command,
                answer,
            };
            self.orders.send(order).await.map_err(|_| ended())?;
            answered.await.unwrap_or_else(|_| Err(ended()))
        })
    }
}

/// The error for a device that cannot be told anything at the moment.
pub fn not_connected() -> ControlError {
    ControlError::Unreachable("it is not connected to your home".to_owned())
}

/// Tell a device what is in `messages`, one after the other.
///
/// They are published at `QoS` 1 and never retained. The broker says whether
/// anybody listens to the topic of a command. If nobody does, the device is
/// not there, whatever it said last.
pub async fn tell(publisher: &Publisher, messages: Vec<Outgoing>) -> Result<(), ControlError> {
    for Outgoing { topic, payload } in messages {
        match publisher.publish(&topic, payload, QoS::AtLeastOnce).await {
            Ok(Accepted::ForSubscribers) => {}
            Ok(Accepted::NoSubscribers) => return Err(not_connected()),
            Err(error) => return Err(ControlError::Unreachable(error.to_string())),
        }
    }
    Ok(())
}
