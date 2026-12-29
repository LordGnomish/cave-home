// SPDX-License-Identifier: Apache-2.0
//! The way from the home to an announced thing.
//!
//! What somebody wants goes to the task of the adapter, which knows what the
//! device understands now, and the answer comes back. Nothing is left behind
//! when the adapter ends: there is nobody then who takes an order.

use crate::entity::Message;
use crate::kinds::Thing;
use crate::routes::Number;
use crate::wish::{AskError, Color, Flash, LightWish, Wish};
use cave_home_hub::command::{self, Climate, Cover, Lock, Temperature};
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use std::num::NonZeroU8;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

/// What a thing is told, and how it is then.
pub struct Asked {
    pub number: Number,
    pub messages: Vec<Message>,
    pub then: Thing,
}

/// Something somebody wants.
pub struct Order {
    pub number: Number,
    pub wish: Wish,
    /// Whoever wants it waits here.
    answer: oneshot::Sender<Result<(), AskError>>,
}

impl Order {
    /// Whether nobody waits for the answer any more. A blind that moves after
    /// somebody has given up would do so for no reason that can be seen.
    pub fn is_given_up(&self) -> bool {
        self.answer.is_closed()
    }

    pub fn answer(self, answer: Result<(), AskError>) {
        // Nobody may be waiting any more.
        let _ = self.answer.send(answer);
    }
}

/// Send an order, and wait for the answer.
async fn ask(orders: &mpsc::Sender<Order>, number: Number, wish: Wish) -> Result<(), AskError> {
    let ended = || AskError::Unreachable("your home does not listen to it".to_owned());
    let (answer, answered) = oneshot::channel();
    let order = Order {
        number,
        wish,
        answer,
    };
    orders.send(order).await.map_err(|_| ended())?;
    answered.await.unwrap_or_else(|_| Err(ended()))
}

/// The [`Control`] of whatever can be asked for something.
pub struct Outlet {
    pub number: Number,
    pub orders: mpsc::Sender<Order>,
}

impl Control for Outlet {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let wish = wanted(command);
        Box::pin(async move {
            ask(&self.orders, self.number, wish?)
                .await
                .map_err(|error| match error {
                    AskError::Unreachable(why) => ControlError::Unreachable(why),
                    AskError::NotSupported => ControlError::NotSupported,
                    other => ControlError::Unsuitable(other.to_string()),
                })
        })
    }
}

/// What the home wants, in the words of this crate.
fn wanted(command: Command) -> Result<Wish, ControlError> {
    let seconds = |time: Option<Duration>| time.map(|time| time.as_secs_f64());
    let flash = |flash: Option<command::Flash>| {
        flash.map(|flash| match flash {
            command::Flash::Short => Flash::Short,
            command::Flash::Long => Flash::Long,
        })
    };
    Ok(match command {
        Command::TurnOn(on) => {
            let mut light = LightWish {
                brightness: on.brightness.map(NonZeroU8::get),
                effect: on.effect,
                transition: seconds(on.transition),
                flash: flash(on.flash),
                ..LightWish::default()
            };
            light.color = match on.color {
                Some(command::Color::Kelvin(kelvin)) => {
                    light.kelvin = Some(kelvin);
                    None
                }
                // How bright it is belongs to the white one.
                Some(command::Color::White) => {
                    light.white = Some(light.brightness.take().unwrap_or(u8::MAX));
                    None
                }
                Some(command::Color::Hs(h, s)) => Some(Color::Hs([h, s])),
                Some(command::Color::Xy(x, y)) => Some(Color::Xy([x, y])),
                Some(command::Color::Rgb(red, green, blue)) => Some(Color::Rgb([red, green, blue])),
                Some(command::Color::Rgbw(red, green, blue, white)) => {
                    Some(Color::Rgbw([red, green, blue, white]))
                }
                Some(command::Color::Rgbww(red, green, blue, cold, warm)) => {
                    Some(Color::Rgbww([red, green, blue, cold, warm]))
                }
                None => None,
            };
            Wish::TurnOn(light)
        }
        Command::TurnOff(off) => Wish::TurnOff {
            transition: seconds(off.transition),
            flash: flash(off.flash),
        },
        Command::Cover(cover) => match cover {
            Cover::Open => Wish::Open,
            Cover::Close => Wish::Close,
            Cover::Stop => Wish::Stop,
            Cover::Position(position) => Wish::Position(position.get()),
            Cover::OpenTilt => Wish::OpenTilt,
            Cover::CloseTilt => Wish::CloseTilt,
            Cover::StopTilt => Wish::StopTilt,
            Cover::TiltPosition(position) => Wish::TiltPosition(position.get()),
        },
        Command::Climate(climate) => match climate {
            // Which mode that is without a switch, the thing itself knows.
            Climate::On(_) => Wish::TurnOn(LightWish::default()),
            Climate::Off => Wish::OFF,
            Climate::Mode(mode) => Wish::Mode(mode.word().to_owned()),
            Climate::Temperature { to, mode } => {
                let (target, low, high) = match to {
                    Temperature::To(target) => (Some(target), None, None),
                    Temperature::Between(low, high) => (None, Some(low), Some(high)),
                };
                Wish::Temperature {
                    target,
                    low,
                    high,
                    mode: mode.map(|mode| mode.word().to_owned()),
                }
            }
            Climate::Humidity(percent) => Wish::Humidity(percent.get()),
            Climate::Preset(mode) => Wish::Preset(mode),
            Climate::FanMode(mode) => Wish::FanMode(mode),
            Climate::SwingMode(mode) => Wish::Swing(mode),
            Climate::SwingHorizontalMode(mode) => Wish::SwingHorizontal(mode),
        },
        Command::Lock(lock, code) => match lock {
            Lock::Lock => Wish::Lock { code },
            Lock::Unlock => Wish::Unlock { code },
            Lock::Open => Wish::Unlatch { code },
        },
        Command::Press => Wish::Press,
        // How long that may take is not in the format, and Home Assistant does not say
        // so either.
        Command::Activate(_) => Wish::Activate,
        Command::Select(option) => Wish::Choose(option),
        Command::Number(value) => Wish::Value(value),
        Command::Fan(fan) => Wish::Fan(fan),
        Command::Valve(valve) => Wish::Valve(valve),
        Command::Siren(siren) => Wish::Siren(siren),
        Command::Vacuum(vacuum) => Wish::Vacuum(vacuum),
        Command::LawnMower(mower) => Wish::LawnMower(mower),
        Command::Humidifier(humidifier) => Wish::Humidifier(humidifier),
        Command::WaterHeater(heater) => Wish::WaterHeater(heater),
        Command::Alarm(alarm, code) => Wish::Alarm { alarm, code },
        Command::Text(text) => Wish::Text(text),
        Command::Date(date) => Wish::Date(date),
        Command::Time(time) => Wish::Time(time),
        Command::DateTime(moment) => Wish::DateTime(moment),
        // No announcement says that it takes any other version, or that it
        // keeps what is there first.
        Command::Install(install) if install.version.is_none() && !install.backup => Wish::Install,
        _ => return Err(ControlError::NotSupported),
    })
}
