// SPDX-License-Identifier: Apache-2.0
//! The way from whoever wants something to the task that talks to the bus.

use super::thing::{Refusal, Wish};
use crate::line::NotSent;
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use std::fmt;
use tokio::sync::{mpsc, oneshot};

/// What somebody wants of the thing at `place`.
#[derive(Debug)]
pub struct Order {
    pub place: usize,
    pub wish: Wish,
    pub answer: oneshot::Sender<Result<(), Failed>>,
}

/// Why a wish did not come true.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    Refused(Refusal),
    NotSent(NotSent),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(Refusal::NotSupported) => ControlError::NotSupported.fmt(f),
            Self::Refused(Refusal::Wrong(why)) => f.write_str(why),
            Self::Refused(Refusal::NotNow(why)) => f.write_str(why),
            Self::NotSent(why) => why.fmt(f),
        }
    }
}

/// One end of the way. Everybody who can want something has one.
#[derive(Debug, Clone)]
pub struct Way(pub mpsc::Sender<Order>);

impl Way {
    /// Want `wish` of the thing at `place`, and wait until it was on the bus.
    pub async fn ask(&self, place: usize, wish: Wish) -> Result<(), Failed> {
        let gone = Failed::NotSent(NotSent::NoConnection);
        let (answer, answered) = oneshot::channel();
        let order = Order {
            place,
            wish,
            answer,
        };
        if self.0.send(order).await.is_err() {
            return Err(gone);
        }
        answered.await.unwrap_or(Err(gone))
    }
}

/// The way for the services of the home itself: lights and switches.
pub struct Handle {
    pub way: Way,
    pub place: usize,
}

impl Control for Handle {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            // Not a `match` with all cases: the home learns more commands, and a
            // lamp on the bus cannot do them before somebody has written how.
            let wish = if let Command::TurnOn { brightness, .. } = command {
                Wish::On { brightness }
            } else if command == Command::TurnOff {
                Wish::Off
            } else {
                return Err(ControlError::NotSupported);
            };
            let answer = self.way.ask(self.place, wish).await;
            answer.map_err(|failed| match failed {
                Failed::Refused(Refusal::NotSupported) => ControlError::NotSupported,
                other => ControlError::Unreachable(other.to_string()),
            })
        })
    }
}
