// SPDX-License-Identifier: Apache-2.0
//! The way from the home to an output of a device.
//!
//! What the home wants goes to the task of the adapter, which knows where the
//! device is reached now, and the answer comes back. So whoever wants
//! something of a lamp needs to know nothing about topics, and nothing is left
//! behind when the adapter ends: there is nobody then who takes an order.

use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, ORDER_LIFETIME, Publisher};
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
/// They count for ten seconds, and are published at `QoS` 0 and never retained: now
/// or not at all. An output does not say what it moves, and nobody expects of a gate
/// any more that it opens when the device is back. The broker says whether anybody
/// listens to the topic of a command. If nobody does, the device is not there,
/// whatever it said last.
pub async fn tell(publisher: &Publisher, messages: Vec<Outgoing>) -> Result<(), ControlError> {
    let publisher = publisher.expiring_after(ORDER_LIFETIME);
    for Outgoing { topic, payload } in messages {
        match publisher.publish(&topic, payload, QoS::AtMostOnce).await {
            Ok(Accepted::ForSubscribers) => {}
            Ok(Accepted::NoSubscribers) => return Err(not_connected()),
            Err(error) => return Err(ControlError::Unreachable(error.to_string())),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasmota::devices::Devices;
    use crate::tasmota::{WAITING_ORDERS, run};
    use cave_home_hub::{Home, HomeConfig};
    use cave_home_mqtt::broker::auth::Authenticator;
    use cave_home_mqtt::broker::{Broker, BrokerConfig};
    use cave_home_mqtt::runtime::Server;
    use cave_home_tasmota::FullTopic;
    use std::time::Duration;
    use tokio::task::yield_now;
    use tokio::time::timeout;

    /// Somebody has a place in the queue when the adapter is stopped, and puts
    /// an order there a moment later. The clock of this test goes on by itself
    /// when nobody does anything any more.
    #[tokio::test(start_paused = true)]
    async fn an_order_that_comes_while_the_adapter_ends_is_answered()
    -> Result<(), Box<dyn std::error::Error>> {
        let name = format!("cave-home-devices-last-order-{}", std::process::id());
        let data_dir = std::env::temp_dir().join(name);
        let home = Home::start(HomeConfig {
            data_dir: data_dir.clone(),
        })?;
        let broker = Broker::new(BrokerConfig::default(), Authenticator::default());
        let server = Server::new(broker);
        let client = server.local_client("tasmota").await?;
        let (orders, waiting) = mpsc::channel(WAITING_ORDERS);
        let (stop, stopped) = oneshot::channel();
        let devices = Devices::new(FullTopic::default(), home.clone(), orders.clone());
        let running = tokio::spawn(run(client, devices, waiting, stopped));

        let place = orders.reserve().await?;
        let _ = stop.send(());
        while !orders.is_closed() {
            yield_now().await;
        }
        let (answer, answered) = oneshot::channel();
        place.send(Order {
            address: "00:00:5E:00:53:01".parse()?,
            output: Output::new(1).ok_or("no output")?,
            command: Command::OFF,
            answer,
        });
        // Nobody has taken the order, so its sender is told that it is gone.
        let answer = timeout(Duration::from_secs(60), answered).await?;
        assert!(answer.is_err());
        running.await?;
        home.stop().await?;
        server.stop().await;
        std::fs::remove_dir_all(data_dir)?;
        Ok(())
    }
}
