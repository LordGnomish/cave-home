// SPDX-License-Identifier: Apache-2.0
//! What the ways to the robots tell the home, and how the home sends an order
//! back.

use super::facts::Facts;
use super::http::{Address, Fault, Http};
use super::order::Order;
use cave_home_hub::ControlError;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, ORDER_LIFETIME, Publisher};
use std::sync::Arc;
use tokio::sync::Notify;

/// Which way something was heard. An address comes before a broker: it knows
/// more, and says whether an order has worked.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum WayId {
    Address(usize),
    /// By the topic of the robot.
    Broker(String),
}

/// The way to a robot.
#[derive(Clone)]
pub enum Way {
    Address {
        http: Arc<Http>,
        /// Told when the robot has to be asked how it is now.
        question: Arc<Notify>,
    },
    Broker {
        publisher: Publisher,
        topic: String,
    },
}

pub enum News {
    /// Everything that is known this way, or that nobody is there any more.
    Heard {
        id: WayId,
        way: Way,
        facts: Option<Box<Facts>>,
    },
    /// Somebody says that there is a robot at this address.
    Found(Address),
}

impl Way {
    /// Ask the robot for `order`.
    pub async fn send(&self, order: &Order) -> Result<(), ControlError> {
        match self {
            Self::Address { http, question } => {
                let done = http.ask(order).await;
                // Also when nobody knows whether it has worked.
                if order.is_followed_by_a_question() {
                    question.notify_one();
                }
                done.map_err(|fault| refusal(&fault))
            }
            Self::Broker { publisher, topic } => {
                let (below, payload) = order.message().ok_or_else(|| {
                    ControlError::Unsuitable(
                        "the robot vacuum can be asked for that only at its address, and does not \
                         answer there"
                            .to_owned(),
                    )
                })?;
                let topic = format!("{topic}/{below}");
                // An order is for now. Valetudo stays signed in while it is away,
                // and at any other `QoS` the broker would keep it until then. On its
                // way it counts for ten seconds.
                let publisher = publisher.expiring_after(ORDER_LIFETIME);
                match publisher.publish(&topic, payload, QoS::AtMostOnce).await {
                    Ok(Accepted::ForSubscribers) => Ok(()),
                    Ok(Accepted::NoSubscribers) => Err(away()),
                    Err(error) => Err(ControlError::Unreachable(error.to_string())),
                }
            }
        }
    }
}

pub fn away() -> ControlError {
    ControlError::Unreachable("the robot vacuum is not connected to your home".to_owned())
}

/// `fault` as whoever has asked reads it.
fn refusal(fault: &Fault) -> ControlError {
    match fault {
        Fault::Refused(_, why) if !why.is_empty() => {
            ControlError::Unsuitable(format!("the robot vacuum has not done it: {why}"))
        }
        Fault::Refused(..) | Fault::Odd(_) => {
            ControlError::Unsuitable("the robot vacuum has not done it".to_owned())
        }
        Fault::NeedsPassword | Fault::WrongPassword => {
            ControlError::Unreachable("the robot vacuum wants another password".to_owned())
        }
        Fault::NoAnswer(_) | Fault::SomethingElse(_) => {
            ControlError::Unreachable("the robot vacuum does not answer".to_owned())
        }
    }
}
