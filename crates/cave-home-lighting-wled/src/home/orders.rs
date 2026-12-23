// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a strip, on its way there.
//!
//! It goes to the task of the strip, which knows what the strip can do, and
//! the answer comes back. So nothing is left behind when the adapter ends:
//! there is nobody then who takes an order.

use super::entities::Thing;
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use std::num::NonZeroU8;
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
    #[error("it has no colors")]
    NoColors,
    #[error("its white cannot be made warmer or colder")]
    OneWhite,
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
        Self::Unreachable(why.to_string())
    }
}

/// A color somebody has asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Rgb([u8; 3]),
    Rgbw([u8; 4]),
    /// White, in Kelvin.
    White(u16),
}

/// How a light is to be, in the words of the home. What is `None` stays as it
/// is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    pub on: bool,
    pub brightness: Option<NonZeroU8>,
    pub color: Option<Color>,
    pub effect: Option<String>,
    pub palette: Option<String>,
    pub speed: Option<u8>,
    pub intensity: Option<u8>,
    /// In tenths of a second.
    pub transition: Option<u16>,
}

/// Something the home wants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    Light(Wanted),
    /// One of the names to choose from.
    Choose(String),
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
        Box::pin(async move {
            let wanted = match command {
                Command::TurnOn(on) => Wanted {
                    on: true,
                    brightness: on.brightness,
                    ..Wanted::default()
                },
                Command::TurnOff(_) => Wanted::default(),
                _ => return Err(ControlError::NotSupported),
            };
            Ok(self.ask(Wish::Light(wanted)).await?)
        })
    }
}
