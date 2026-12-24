// SPDX-License-Identifier: Apache-2.0
//! The way from whoever wants something to the task that talks to the bus.

use super::thing::{Refusal, Wish};
use crate::line::NotSent;
use cave_home_hub::command::{Climate, Cover, Temperature, TurnOn};
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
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
    /// So many wait already that the bus does not keep up with them.
    TooMany,
    NotSent(NotSent),
}

/// The same in a sentence, behind the words that the device cannot be reached.
const TOO_MANY: &str = "too many commands for it are waiting for the KNX cable already";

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

/// The way for the services of the home.
pub struct Handle {
    pub way: Way,
    pub place: usize,
}

impl Control for Handle {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let wish = wish(&command)?;
            let answer = self.way.ask(self.place, wish).await;
            answer.map_err(|failed| match failed {
                Failed::Refused(Refusal::NotSupported) => ControlError::NotSupported,
                Failed::Refused(Refusal::Unsuitable(why)) => ControlError::Unsuitable(why),
                Failed::TooMany => ControlError::Unreachable(TOO_MANY.to_owned()),
                Failed::NotSent(why) => ControlError::Unreachable(why.to_string()),
            })
        })
    }
}

/// KNX has no effects and does not flash, and how long a dimmer takes is set in
/// the dimmer. No light here says that it can do such things, so none is asked.
fn wish(command: &Command) -> Result<Wish, ControlError> {
    Ok(match command {
        Command::TurnOn(TurnOn {
            brightness, color, ..
        }) => Wish::On {
            brightness: *brightness,
            color: *color,
        },
        Command::TurnOff(_) => Wish::Off,
        Command::Cover(command) => match command {
            Cover::Open => Wish::Open,
            Cover::Close => Wish::Close,
            // The slats and the blind have one motor.
            Cover::Stop | Cover::StopTilt => Wish::Stop,
            Cover::Position(position) => Wish::Position(position.get()),
            Cover::OpenTilt => Wish::OpenTilt,
            Cover::CloseTilt => Wish::CloseTilt,
            Cover::TiltPosition(position) => Wish::TiltPosition(position.get()),
        },
        Command::Climate(command) => match command {
            // It goes on in the mode it was in, or the bus knows.
            Climate::On(_) => Wish::ON,
            Climate::Off => Wish::Off,
            Climate::Mode(mode) => Wish::Mode(*mode),
            Climate::Temperature {
                to: Temperature::To(degrees),
                mode,
            } => Wish::Temperature {
                degrees: *degrees,
                mode: *mode,
            },
            Climate::Preset(preset) => Wish::Preset(preset.clone()),
            // No thermostat here says that it has any of these.
            Climate::Temperature {
                to: Temperature::Between(..),
                ..
            }
            | Climate::Humidity(_)
            | Climate::FanMode(_)
            | Climate::SwingMode(_)
            | Climate::SwingHorizontalMode(_) => return Err(ControlError::NotSupported),
        },
        // A scene on the bus knows no transition, as in Home Assistant.
        Command::Activate(_) => Wish::Activate,
        _ => return Err(ControlError::NotSupported),
    })
}
