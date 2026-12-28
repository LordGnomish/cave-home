// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a heat pump, on its way there.
//!
//! It goes to the task that speaks with the device, and the answer comes back.
//! So nothing is left behind when the adapter ends: there is nobody then who
//! takes an order.

use super::entities::Thing;
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};

/// Why a heat pump has not done something. The sentences are for the household.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotDone {
    #[error("the heat pump does not answer — check that it is on and connected")]
    Away,
    #[error("the heat pump has not done it — try it again in a few minutes")]
    NotTaken,
    #[error("the maker of the heat pump takes nothing more from your home until {0}")]
    NoMoreUntil(String),
    #[error(
        "the heat pump was set very often lately, and your home spares its memory until {0} — \
         look for a rule that switches it back and forth"
    )]
    Enough(String),
    #[error("the maker of the heat pump cannot be reached — try it again in a few minutes")]
    MakerAway,
    #[error(
        "your home is not signed in with the maker of the heat pump — sign in again \
         with `cave-home vicare sign-in`"
    )]
    NotSignedIn,
    #[error("your home does not listen to the heat pump any more")]
    Ended,
    #[error("the heat pump cannot do that")]
    CannotDoThat,
    /// It can, and not as things are. This is the whole sentence.
    #[error("{0}")]
    Unsuitable(String),
}

impl From<NotDone> for ControlError {
    fn from(why: NotDone) -> Self {
        match why {
            NotDone::CannotDoThat => Self::NotSupported,
            NotDone::Unsuitable(why) => Self::Unsuitable(why),
            // It is there, and it is the home that does not want to.
            why @ NotDone::Enough(_) => Self::Unsuitable(why.to_string()),
            other => Self::Unreachable(other.to_string()),
        }
    }
}

impl From<ControlError> for NotDone {
    fn from(why: ControlError) -> Self {
        match why {
            ControlError::NotSupported => Self::CannotDoThat,
            ControlError::Unsuitable(why)
            | ControlError::Unreachable(why)
            | ControlError::NotDone(why)
            | ControlError::WrongCode(why)
            | ControlError::NoCodeNow(why) => Self::Unsuitable(why),
        }
    }
}

pub type Answer = Result<(), NotDone>;

/// More heat for a while. What is `None` is as the settings say.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MoreHeat {
    pub lasts: Option<Duration>,
    /// How warm the hot water is to be, in °C.
    pub hot_water: Option<f64>,
    /// How many degrees warmer the rooms are to be.
    pub rooms_by: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    Command(Command),
    MoreHeat(MoreHeat),
}

pub struct Order {
    /// Which device, by its key.
    pub device: String,
    pub thing: Thing,
    pub wish: Wish,
    /// Whoever wants it waits here.
    pub answer: oneshot::Sender<Answer>,
}

/// The way to one entity.
#[derive(Clone)]
pub struct Way {
    pub device: String,
    pub thing: Thing,
    pub orders: mpsc::Sender<Order>,
}

impl Way {
    /// Ask for `wish`, and wait for what becomes of it.
    pub async fn ask(&self, wish: Wish) -> Answer {
        let (answer, answered) = oneshot::channel();
        let order = Order {
            device: self.device.clone(),
            thing: self.thing,
            wish,
            answer,
        };
        let sent = self.orders.send(order).await;
        sent.map_err(|_| NotDone::Ended)?;
        answered.await.unwrap_or(Err(NotDone::Ended))
    }
}

impl Control for Way {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move { Ok(self.ask(Wish::Command(command)).await?) })
    }
}
