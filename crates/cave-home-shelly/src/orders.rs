// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a device, on its way there.
//!
//! A device does one thing after the other. What waits meanwhile and would not
//! be seen any more, because something newer sets the same, is left out;
//! whoever wanted it hears what became of the newer one. So a finger on a
//! slider costs a handful of messages and not fifty.

use crate::thing::Target;
use crate::value::Fields;
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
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
    #[error("it has too much to do at the moment — try it again")]
    Busy,
}

impl From<NotDone> for ControlError {
    fn from(why: NotDone) -> Self {
        match why {
            NotDone::CannotDoThat => Self::NotSupported,
            why => Self::Unreachable(why.to_string()),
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
    /// In degrees Celsius.
    Temperature(f64),
    /// `heat`, `cool` or `off`.
    Mode(String),
    /// One of the programmes of a thermostat.
    Preset(String),
    Number(f64),
    /// One of the names to choose from.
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
#[derive(Debug, Clone, PartialEq)]
pub struct Order {
    /// The method, or the path without its parameters.
    pub to: String,
    pub params: Fields,
    /// The part of the device it is for.
    pub part: String,
    /// What it sets: `on`, `brightness`, `position`.
    pub sets: Vec<&'static str>,
}

impl Order {
    /// Whether nobody would see anything of `earlier` once this is done.
    fn covers(&self, earlier: &Self) -> bool {
        self.part == earlier.part && earlier.sets.iter().all(|set| self.sets.contains(set))
    }
}

pub type Answer = Result<(), NotDone>;

/// An order, and everybody who waits for what becomes of it.
pub struct Waiting {
    pub order: Order,
    answers: Vec<oneshot::Sender<Answer>>,
}

impl Waiting {
    pub fn is_done(self, answer: Answer) {
        for one in self.answers {
            // Nobody may be waiting any more.
            let _ = one.send(answer);
        }
    }
}

/// The orders for one device.
#[derive(Default)]
pub struct Orders {
    /// `Err` while the device takes none, for this reason.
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
        let mut queue = self.waiting.lock();
        loop {
            let next = queue.waiting.pop_front()?;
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
            waiting.is_done(Err(why));
        }
    }
}

/// The way from the home to one function of a device.
pub struct Way {
    pub target: Target,
    pub orders: Arc<Orders>,
}

impl Way {
    async fn ask(&self, wish: Wish) -> Answer {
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
        let wish = match command {
            Command::TurnOn { brightness } => Wish::On(Glow {
                brightness: brightness.map(std::num::NonZeroU8::get),
                ..Glow::default()
            }),
            Command::TurnOff => Wish::Off { transition: None },
        };
        Box::pin(async move { Ok(self.ask(wish).await?) })
    }
}
