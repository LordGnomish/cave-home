// SPDX-License-Identifier: Apache-2.0
//! What the home wants of a garden, on its way to the controller.
//!
//! The controller hears one thing after the other. A stop goes to the front, and
//! what waits to open then does not open any more.

use super::durations::LONGEST;
use super::said::ProgramKey;
use cave_home_hub::command::Valve;
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use thiserror::Error;
use tokio::sync::{Notify, oneshot};

/// How many can wait for one controller. All stations of the largest one, 200,
/// can be closed at once.
const MOST: usize = 256;

/// The longest rain delay a controller takes, in hours.
pub const LONGEST_DELAY: u16 = 32_767;

/// Something a controller is to do. A station has its number from 0 on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    /// For as long as the household has set.
    Open(usize),
    /// For so many seconds from now on, also if it runs already.
    Run(usize, u32),
    Close(usize),
    StopAll,
    /// So many hours, 0 ends it.
    RainDelay(u16),
    /// So many seconds, 0 ends it.
    Pause(u32),
    /// Water at all, or do not.
    Enable(bool),
    EnableProgram(ProgramKey, bool),
    StartProgram(ProgramKey),
    /// So many minutes when somebody opens it. That is for the home to know.
    Duration(usize, u16),
}

impl Order {
    /// Whether water runs when it is done.
    pub const fn waters(&self) -> bool {
        matches!(self, Self::Open(_) | Self::Run(..) | Self::StartProgram(_))
    }
}

/// Why it was not done. The sentences are for the household.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NotDone {
    #[error("it does not answer — check that it has power")]
    NoAnswer,
    #[error("it does not answer — the water may be running all the same, look at it in a moment")]
    MayRun,
    #[error("it did not take the command — try it again")]
    NotTaken,
    #[error("the password for it is not right any more")]
    Password,
    #[error("it has too much to do at the moment — try it again")]
    Busy,
    #[error("the garden does not open this station by itself, or too many are waiting already")]
    NotPermitted,
    #[error("the garden does not have this program any more")]
    NoProgram,
    #[error(
        "it is open together with other stations — close the one that opens them, or stop \
         everything"
    )]
    Together,
    #[error("everything was stopped before it was its turn")]
    Stopped,
    #[error("it cannot do that")]
    CannotDoThat,
}

impl From<NotDone> for ControlError {
    fn from(why: NotDone) -> Self {
        match why {
            NotDone::CannotDoThat => Self::NotSupported,
            NotDone::NotPermitted | NotDone::NoProgram | NotDone::Together | NotDone::Stopped => {
                Self::Unsuitable(why.to_string())
            }
            why => Self::Unreachable(why.to_string()),
        }
    }
}

pub type Answer = Result<(), NotDone>;

/// An order, and whoever waits for what becomes of it.
pub struct Waiting {
    pub order: Order,
    pub answer: oneshot::Sender<Answer>,
}

/// The orders for one controller.
pub struct Orders {
    queue: Mutex<Queue>,
    /// Told when there is one.
    news: Notify,
}

struct Queue {
    /// Why it takes no orders, `None` if it does.
    closed: Option<NotDone>,
    waiting: VecDeque<Waiting>,
}

impl Default for Orders {
    fn default() -> Self {
        Self {
            queue: Mutex::new(Queue {
                closed: Some(NotDone::NoAnswer),
                waiting: VecDeque::new(),
            }),
            news: Notify::new(),
        }
    }
}

impl Orders {
    /// Ask for `order`, and wait until the controller has answered.
    async fn ask(&self, order: Order) -> Answer {
        let (answer, answered) = oneshot::channel();
        self.add(Waiting { order, answer })?;
        self.news.notify_one();
        answered.await.unwrap_or(Err(NotDone::NoAnswer))
    }

    fn add(&self, new: Waiting) -> Answer {
        let mut queue = self.queue.lock();
        if let Some(why) = queue.closed {
            return Err(why);
        }
        if new.order == Order::StopAll {
            let before = std::mem::take(&mut queue.waiting);
            for earlier in before {
                if earlier.order.waters() {
                    let _ = earlier.answer.send(Err(NotDone::Stopped));
                } else {
                    queue.waiting.push_back(earlier);
                }
            }
            queue.waiting.push_front(new);
        } else if queue.waiting.len() < MOST {
            queue.waiting.push_back(new);
        } else {
            return Err(NotDone::Busy);
        }
        drop(queue);
        Ok(())
    }

    /// The next one. One that waters and that nobody waits for any more is left
    /// out: nobody would know why the water runs. All others are done.
    pub fn next(&self) -> Option<Waiting> {
        loop {
            let next = self.queue.lock().waiting.pop_front()?;
            if !(next.order.waters() && next.answer.is_closed()) {
                return Some(next);
            }
        }
    }

    /// The next one if it is to stop everything.
    pub fn next_stop(&self) -> Option<Waiting> {
        let waiting = &mut self.queue.lock().waiting;
        let is_stop = waiting.front()?.order == Order::StopAll;
        is_stop.then(|| waiting.pop_front()).flatten()
    }

    /// Wait until there may be one.
    pub async fn news(&self) {
        self.news.notified().await;
    }

    /// The controller takes orders from now on.
    pub fn open(&self) {
        self.queue.lock().closed = None;
    }

    /// It takes none any more. Those that wait hear why, and who wanted water to
    /// end hears that it may still run.
    pub fn close(&self, why: NotDone) {
        let waiting = {
            let mut queue = self.queue.lock();
            queue.closed = Some(why);
            std::mem::take(&mut queue.waiting)
        };
        for one in waiting {
            let ends_water = matches!(one.order, Order::Close(_) | Order::StopAll);
            let why = match why {
                NotDone::NoAnswer if ends_water => NotDone::MayRun,
                why => why,
            };
            let _ = one.answer.send(Err(why));
        }
    }
}

/// What an entity is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Station(usize),
    Duration(usize),
    RainDelay,
    /// The switch of the whole garden.
    Garden {
        can_pause: bool,
    },
    Stop,
    Program(ProgramKey),
    StartProgram(ProgramKey),
}

/// The way from the home to one thing in the garden.
pub struct Way {
    pub target: Target,
    pub orders: Arc<Orders>,
}

impl Way {
    pub async fn ask(&self, order: Order) -> Result<(), ControlError> {
        Ok(self.orders.ask(order).await?)
    }

    fn order(&self, command: &Command) -> Option<Order> {
        Some(match (&self.target, command) {
            (Target::Station(station), Command::Valve(Valve::Open)) => Order::Open(*station),
            (Target::Station(station), Command::Valve(Valve::Close)) => Order::Close(*station),
            (Target::Duration(station), Command::Number(minutes)) => {
                Order::Duration(*station, whole(*minutes, LONGEST).max(1))
            }
            (Target::RainDelay, Command::Number(hours)) => {
                Order::RainDelay(whole(*hours, LONGEST_DELAY))
            }
            (Target::Garden { .. }, Command::TurnOn(_)) => Order::Enable(true),
            (Target::Garden { .. }, Command::TurnOff(_)) => Order::Enable(false),
            (Target::Stop, Command::Press) => Order::StopAll,
            (Target::Program(key), Command::TurnOn(_)) => Order::EnableProgram(key.clone(), true),
            (Target::Program(key), Command::TurnOff(_)) => Order::EnableProgram(key.clone(), false),
            (Target::StartProgram(key), Command::Press) => Order::StartProgram(key.clone()),
            _ => return None,
        })
    }
}

impl Control for Way {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let order = self.order(&command).ok_or(ControlError::NotSupported)?;
            self.ask(order).await
        })
    }
}

/// `number` as a whole one from 0 to `most`: what has begun counts, so that a
/// delay of half an hour is one of an hour and not none.
pub fn whole(number: f64, most: u16) -> u16 {
    let number = number.ceil().clamp(0.0, f64::from(most));
    // The text of a whole number in these limits is one of them.
    format!("{number:.0}").parse().unwrap_or(most)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_whole_and_within_its_limits() {
        for (number, expected) in [(0.0, 0), (0.5, 1), (24.0, 24), (99.0, 48), (-3.0, 0)] {
            assert_eq!(whole(number, 48), expected, "{number}");
        }
    }

    /// Somebody has given up waiting. A valve that opens now would do so for no
    /// reason; one that closes does no harm.
    #[test]
    fn nobody_waits_for_it_any_more() {
        let orders = Orders::default();
        orders.open();
        for order in [Order::Open(0), Order::Close(1), Order::Run(2, 60)] {
            let (answer, _) = oneshot::channel();
            assert_eq!(orders.add(Waiting { order, answer }), Ok(()));
        }
        let next = orders.next().map(|next| next.order);
        assert_eq!(next, Some(Order::Close(1)));
        assert!(orders.next().is_none());
    }

    #[test]
    fn there_is_an_end_to_what_waits_but_not_for_a_stop() {
        let orders = Orders::default();
        let mut answers = Vec::new();
        let mut add = |order| {
            let (answer, answered) = oneshot::channel();
            answers.push(answered);
            orders.add(Waiting { order, answer })
        };
        assert_eq!(add(Order::Close(0)), Err(NotDone::NoAnswer));
        orders.open();
        for station in 0..MOST {
            assert_eq!(add(Order::Close(station)), Ok(()));
        }
        assert_eq!(add(Order::Close(0)), Err(NotDone::Busy));
        assert_eq!(add(Order::StopAll), Ok(()));
        assert_eq!(orders.next().map(|next| next.order), Some(Order::StopAll));
        assert_eq!(orders.next().map(|next| next.order), Some(Order::Close(0)));
        // Everybody hears what became of it. Who wanted water to end hears that it
        // may still run.
        assert_eq!(add(Order::Open(0)), Ok(()));
        orders.close(NotDone::NoAnswer);
        let heard = answers.iter_mut().filter_map(|one| one.try_recv().ok());
        let mut expected = vec![Err(NotDone::MayRun); MOST - 1];
        expected.push(Err(NotDone::NoAnswer));
        assert_eq!(heard.collect::<Vec<_>>(), expected);
    }
}
