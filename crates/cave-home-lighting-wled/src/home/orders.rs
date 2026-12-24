// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a strip, on its way there.
//!
//! It goes to the task of the strip, which knows what the strip can do, and
//! the answer comes back. So nothing is left behind when the adapter ends:
//! there is nobody then who takes an order.

use super::entities::Thing;
use super::way::Again;
use crate::change::{Change, Target, nightlight, preset};
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use serde_json::Value;
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};

/// Why a strip has not done something. The sentences are for the household.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotDone {
    #[error("it does not answer — check that it has power")]
    NoAnswer,
    #[error("it did not take the command — try it again")]
    NotTaken,
    #[error("it has no time at the moment — try it again")]
    Busy,
    #[error("it cannot do that")]
    CannotDoThat,
    #[error("this part of the light strip is not there any more")]
    PartIsGone,
    #[error("it has no effect with the name `{0}`")]
    NoEffect(String),
    #[error("it has no palette with the name `{0}`")]
    NoPalette(String),
    #[error("there is no `{0}` to choose")]
    NoOption(String),
    #[error("your home does not listen to it any more")]
    Ended,
}

impl From<NotDone> for ControlError {
    fn from(why: NotDone) -> Self {
        match why {
            NotDone::CannotDoThat => Self::NotSupported,
            NotDone::PartIsGone
            | NotDone::NoEffect(_)
            | NotDone::NoPalette(_)
            | NotDone::NoOption(_) => Self::Unsuitable(why.to_string()),
            NotDone::NoAnswer | NotDone::NotTaken | NotDone::Busy | NotDone::Ended => {
                Self::Unreachable(why.to_string())
            }
        }
    }
}

/// An effect and what it is made of. What is `None` stays as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effect {
    pub name: Option<String>,
    pub palette: Option<String>,
    pub speed: Option<u8>,
    pub intensity: Option<u8>,
}

/// Something the home wants.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    /// What it can want of every device of this kind.
    Command(Command),
    Effect(Effect),
}

/// Something the strip is to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    /// It is to be like this, or a part of it.
    Change(Target, Change),
    /// It is to show what is saved under this number, or go through it.
    Preset(u8),
    Nightlight(bool),
}

impl Task {
    /// The message for it. `is_alone` says that the strip has one part.
    pub fn body(&self, is_alone: bool) -> Value {
        match self {
            Self::Change(target, change) => change.body(*target, is_alone),
            Self::Preset(id) => preset(*id),
            Self::Nightlight(on) => nightlight(*on),
        }
    }

    /// Whether nothing of `earlier` is left once this has been done too.
    pub fn covers(&self, earlier: &Self) -> bool {
        match (self, earlier) {
            (Self::Change(target, change), Self::Change(before, earlier)) => {
                target == before && change.covers(earlier)
            }
            (Self::Nightlight(_), Self::Nightlight(_)) => true,
            // What is saved can be a part of a look, or a command that does
            // something else the second time
            // (<https://kno.wled.ge/features/presets/#how-to-use>).
            _ => false,
        }
    }

    /// When it may go out once more.
    pub const fn again(&self) -> Again {
        match self {
            Self::Preset(_) => Again::Unheard,
            Self::Change(..) | Self::Nightlight(_) => Again::Lost,
        }
    }
}

pub type Answer = Result<(), NotDone>;

/// A wish on its way to a strip.
pub struct Order {
    pub thing: Thing,
    pub wish: Wish,
    /// Whoever wants it waits here.
    pub answer: oneshot::Sender<Answer>,
}

/// The way to one entity of a strip.
#[derive(Clone)]
pub struct Way {
    pub thing: Thing,
    pub orders: mpsc::Sender<Order>,
}

impl Way {
    /// Ask for `wish`, and wait until the strip has answered.
    pub async fn ask(&self, wish: Wish) -> Answer {
        let (answer, answered) = oneshot::channel();
        let order = Order {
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
