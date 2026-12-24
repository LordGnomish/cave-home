// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a device, on its way there.
//!
//! A device does one thing after the other. What waits meanwhile and would not
//! be seen any more, because something newer sets the same, is left out;
//! whoever wanted it hears what became of the newer one. So a finger on a
//! slider costs a handful of messages and not fifty.

use crate::gen2::things::BY_ITSELF;
use crate::thing::Target;
use crate::value::Fields;
use cave_home_hub::command::{self, Climate, Cover, Fan, HvacMode, Temperature};
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{Notify, oneshot};

/// How many different things can wait for one device.
const MOST: usize = 32;

/// Why a device has not done something. The sentences are for the household.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NotDone {
    #[error("it does not answer — check that it has power")]
    NoAnswer,
    #[error("it did not take the command — try it again")]
    NotTaken,
    #[error("the password for it is not right any more")]
    Password,
    #[error("it cannot do that")]
    CannotDoThat,
    #[error(
        "it has tripped and can only be switched on at the circuit breaker itself — find out why \
         it has tripped before you do"
    )]
    Tripped,
    #[error("it has too much to do at the moment — try it again")]
    Busy,
}

impl From<NotDone> for ControlError {
    fn from(why: NotDone) -> Self {
        match why {
            NotDone::CannotDoThat => Self::NotSupported,
            NotDone::NoAnswer | NotDone::Password => Self::Unreachable(why.to_string()),
            // It was asked, or is to be asked again.
            NotDone::NotTaken | NotDone::Tripped | NotDone::Busy => Self::NotDone(why.to_string()),
        }
    }
}

/// What the home can want, in its own words.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    On(Glow),
    Off {
        /// In seconds.
        transition: Option<f64>,
    },
    Open,
    Close,
    Stop,
    /// From 0, closed, to 100.
    Position(u8),
    OpenTilt,
    CloseTilt,
    StopTilt,
    Tilt(u8),
    /// Of a fan, from 1 to 100.
    Speed(u8),
    Press,
    Set(Setting),
}

/// What a thermostat, a number, a choice and a text can be set to.
#[derive(Debug, Clone, PartialEq)]
pub enum Setting {
    /// How warm it is to be, in degrees Celsius.
    Temperature(f64),
    /// One of the `hvac_modes` of a thermostat: `heat`, `cool` or `off`.
    HvacMode(String),
    /// One of its `preset_modes`, or of those of a fan.
    PresetMode(String),
    Number(f64),
    /// One of the `options` of a choice.
    Option(String),
    Text(String),
}

/// A colour in one of the forms a device knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Kelvin(u32),
    Rgb([u8; 3]),
    Rgbw([u8; 4]),
}

/// How a light is to be when it goes on. What is `None` stays as it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Glow {
    /// From 1 to 255.
    pub brightness: Option<u8>,
    pub color: Option<Color>,
    pub effect: Option<String>,
    /// In seconds.
    pub transition: Option<f64>,
}

/// Something a device is to do, in its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    /// The method, or the path without its parameters.
    pub to: String,
    pub params: Fields,
    /// The part of the device it is for.
    pub part: String,
    /// What it sets: `on`, `brightness`, `position`. Nothing for a press.
    pub sets: Vec<&'static str>,
}

impl Order {
    /// Whether nobody would see anything of `earlier` once this is done. A
    /// press sets nothing, and each one counts.
    fn covers(&self, earlier: &Self) -> bool {
        self.part == earlier.part
            && !earlier.sets.is_empty()
            && earlier.sets.iter().all(|set| self.sets.contains(set))
    }
}

pub type Answer = Result<(), NotDone>;

/// An order, and everybody who waits for what becomes of it.
pub struct Waiting {
    pub order: Order,
    answers: Vec<oneshot::Sender<Answer>>,
}

impl Waiting {
    pub fn hears(self, answer: Answer) {
        for one in self.answers {
            // Nobody may be waiting any more.
            let _ = one.send(answer);
        }
    }
}

/// The orders for one device.
#[derive(Default)]
pub struct Orders {
    waiting: Mutex<Queue>,
    /// Told when there is one.
    news: Notify,
}

struct Queue {
    /// Why the device takes no orders, `None` if it does.
    closed: Option<NotDone>,
    waiting: VecDeque<Waiting>,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            closed: Some(NotDone::NoAnswer),
            waiting: VecDeque::new(),
        }
    }
}

impl Orders {
    /// Ask for `order`, and wait until the device has answered.
    async fn ask(&self, order: Order) -> Answer {
        let (answer, answered) = oneshot::channel();
        self.add(order, answer)?;
        self.news.notify_one();
        answered.await.unwrap_or(Err(NotDone::NoAnswer))
    }

    fn add(&self, order: Order, answer: oneshot::Sender<Answer>) -> Answer {
        let mut queue = self.waiting.lock();
        if let Some(why) = queue.closed {
            return Err(why);
        }
        let mut answers = Vec::new();
        let before = std::mem::take(&mut queue.waiting);
        for mut earlier in before {
            if order.covers(&earlier.order) {
                answers.append(&mut earlier.answers);
            } else {
                queue.waiting.push_back(earlier);
            }
        }
        if queue.waiting.len() >= MOST {
            return Err(NotDone::Busy);
        }
        answers.push(answer);
        queue.waiting.push_back(Waiting { order, answers });
        drop(queue);
        Ok(())
    }

    /// The next one. Those that nobody waits for any more are left out: a lamp
    /// that goes on after somebody has given up would do so for no reason that
    /// can be seen.
    pub fn next(&self) -> Option<Waiting> {
        loop {
            let next = self.waiting.lock().waiting.pop_front()?;
            if !next.answers.iter().all(oneshot::Sender::is_closed) {
                return Some(next);
            }
        }
    }

    /// Wait until there may be one.
    pub async fn news(&self) {
        self.news.notified().await;
    }

    /// The device takes orders from now on.
    pub fn open(&self) {
        self.waiting.lock().closed = None;
    }

    /// The device takes none any more. Those that wait hear why.
    pub fn close(&self, why: NotDone) {
        let waiting = {
            let mut queue = self.waiting.lock();
            queue.closed = Some(why);
            std::mem::take(&mut queue.waiting)
        };
        for waiting in waiting {
            waiting.hears(Err(why));
        }
    }
}

/// The way from the home to one function of a device.
pub struct Way {
    pub target: Target,
    pub orders: Arc<Orders>,
}

impl Way {
    pub async fn ask(&self, wish: Wish) -> Result<(), ControlError> {
        let orders = match &self.target {
            Target::Gen1(target) => target.orders(&wish)?,
            Target::Gen2(target) => target.orders(&wish)?,
        };
        for order in orders {
            self.orders.ask(order).await?;
        }
        Ok(())
    }
}

impl Control for Way {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            for wish in Wish::of(command)? {
                self.ask(wish).await?;
            }
            Ok(())
        })
    }
}

impl Wish {
    /// `command` in the words of this adapter, one after the other. The home
    /// asks an entity only for what it has said it can do.
    fn of(command: Command) -> Result<Vec<Self>, ControlError> {
        let seconds = |time: Option<Duration>| time.map(|time| time.as_secs_f64());
        let mode = |mode: HvacMode| Self::Set(Setting::HvacMode(mode.word().to_owned()));
        Ok(vec![match command {
            Command::TurnOn(on) => Self::On(Glow {
                brightness: on.brightness.map(NonZeroU8::get),
                color: match on.color {
                    None => None,
                    Some(command::Color::Kelvin(kelvin)) => Some(Color::Kelvin(kelvin)),
                    Some(command::Color::Rgb(r, g, b)) => Some(Color::Rgb([r, g, b])),
                    Some(command::Color::Rgbw(r, g, b, w)) => Some(Color::Rgbw([r, g, b, w])),
                    Some(_) => return Err(ControlError::NotSupported),
                },
                effect: on.effect,
                transition: seconds(on.transition),
            }),
            Command::TurnOff(off) => Self::Off {
                transition: seconds(off.transition),
            },
            Command::Cover(cover) => match cover {
                Cover::Open => Self::Open,
                Cover::Close => Self::Close,
                Cover::Stop => Self::Stop,
                Cover::Position(position) => Self::Position(position.get()),
                Cover::OpenTilt => Self::OpenTilt,
                Cover::CloseTilt => Self::CloseTilt,
                Cover::StopTilt => Self::StopTilt,
                Cover::TiltPosition(position) => Self::Tilt(position.get()),
            },
            Command::Climate(climate) => match climate {
                Climate::On(Some(wanted)) | Climate::Mode(wanted) => mode(wanted),
                Climate::Off => mode(HvacMode::Off),
                Climate::Temperature {
                    to: Temperature::To(degrees),
                    mode: wanted,
                } => {
                    let wanted = wanted.map(mode).into_iter();
                    let warm = Self::Set(Setting::Temperature(degrees));
                    return Ok(wanted.chain([warm]).collect());
                }
                Climate::Preset(preset) => Self::Set(Setting::PresetMode(preset)),
                _ => return Err(ControlError::NotSupported),
            },
            Command::Fan(fan) => match fan {
                // By itself it knows how fast.
                Fan::On {
                    preset: Some(mode), ..
                } if mode == BY_ITSELF => Self::Set(Setting::PresetMode(mode)),
                Fan::On {
                    speed: Some(speed), ..
                }
                | Fan::Speed(speed) => Self::Speed(speed.get()),
                Fan::On { .. } => Self::On(Glow::default()),
                Fan::Off => Self::Off { transition: None },
                Fan::Preset(mode) => Self::Set(Setting::PresetMode(mode)),
                Fan::Oscillate(_) | Fan::Direction(_) => return Err(ControlError::NotSupported),
            },
            Command::Press => Self::Press,
            Command::Number(number) => Self::Set(Setting::Number(number)),
            Command::Text(text) => Self::Set(Setting::Text(text)),
            Command::Select(option) => Self::Set(Setting::Option(option)),
            _ => return Err(ControlError::NotSupported),
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(part: &str, sets: &[&'static str]) -> Order {
        Order {
            to: "Light.Set".to_owned(),
            params: Fields::new(),
            part: part.to_owned(),
            sets: sets.to_vec(),
        }
    }

    fn add(orders: &Orders, order: Order) -> Result<oneshot::Receiver<Answer>, NotDone> {
        let (answer, answered) = oneshot::channel();
        orders.add(order, answer)?;
        Ok(answered)
    }

    #[test]
    fn a_newer_order_stands_for_those_that_set_the_same() -> Result<(), NotDone> {
        let orders = Orders::default();
        orders.open();
        let mut old = add(&orders, order("light:0", &["on"]))?;
        let mut color = add(&orders, order("light:0", &["on", "color"]))?;
        let mut other = add(&orders, order("light:1", &["on"]))?;
        let mut new = add(&orders, order("light:0", &["on", "brightness"]))?;
        // The colour is still to be set, and the other lamp as well.
        let first = orders.next().ok_or(NotDone::Busy)?;
        assert_eq!(first.order, order("light:0", &["on", "color"]));
        first.hears(Ok(()));
        assert_eq!(color.try_recv(), Ok(Ok(())));
        assert_eq!(old.try_recv(), Ok(Ok(())), "the colour has set it too");
        let second = orders.next().ok_or(NotDone::Busy)?;
        assert_eq!(second.order, order("light:1", &["on"]));
        second.hears(Err(NotDone::NotTaken));
        assert_eq!(other.try_recv(), Ok(Err(NotDone::NotTaken)));
        orders.next().ok_or(NotDone::Busy)?.hears(Ok(()));
        assert_eq!(new.try_recv(), Ok(Ok(())));
        assert!(orders.next().is_none());
        Ok(())
    }

    #[test]
    fn a_button_is_pressed_as_often_as_somebody_wants() -> Result<(), NotDone> {
        let orders = Orders::default();
        orders.open();
        let waiting = [
            add(&orders, order("button:200", &[]))?,
            add(&orders, order("button:200", &[]))?,
        ];
        let mut presses = 0;
        while orders.next().is_some() {
            presses += 1;
        }
        assert_eq!(presses, waiting.len());
        Ok(())
    }

    #[test]
    fn a_device_has_only_so_much_to_do() -> Result<(), NotDone> {
        let orders = Orders::default();
        orders.open();
        let mut waiting = Vec::new();
        for number in 0..MOST {
            waiting.push(add(&orders, order(&number.to_string(), &["on"]))?);
        }
        let more = add(&orders, order("more", &["on"])).err();
        assert_eq!(more, Some(NotDone::Busy));
        // One that stands for another one has its place.
        waiting.push(add(&orders, order("3", &["on"]))?);
        assert_eq!(waiting.len(), MOST + 1);
        Ok(())
    }

    #[test]
    fn what_nobody_waits_for_is_not_done() -> Result<(), NotDone> {
        let orders = Orders::default();
        assert_eq!(
            add(&orders, order("light:0", &["on"])).err(),
            Some(NotDone::NoAnswer),
            "nobody is there yet"
        );
        orders.open();
        drop(add(&orders, order("light:0", &["on"]))?);
        assert!(orders.next().is_none());
        let mut waiting = add(&orders, order("light:0", &["on"]))?;
        orders.close(NotDone::Password);
        assert_eq!(waiting.try_recv(), Ok(Err(NotDone::Password)));
        let late = add(&orders, order("light:0", &["on"])).err();
        assert_eq!(late, Some(NotDone::Password));
        Ok(())
    }
}
