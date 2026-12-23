// SPDX-License-Identifier: Apache-2.0
//! The way from the home to a robot, however it is reached at the moment.

use super::facts::{Can, Room};
use super::map::Map;
use super::news::{Way, away};
use super::order::{ChangeOfQuiet, Order};
use super::view::shifted;
use cave_home_hub::command::{Time, Vacuum};
use cave_home_hub::{BoxFuture, Clock, Command, Control, ControlError};
use parking_lot::RwLock;
use std::collections::BTreeMap;
use std::sync::Arc;

/// A robot that is there: the best way to it, and what can be asked of it.
#[derive(Clone)]
pub struct Reach {
    pub way: Way,
    pub can: Arc<Can>,
    pub rooms: Arc<Vec<Room>>,
    pub map: Option<Arc<Map>>,
}

/// The robots that are there, by what the home knows them by.
#[derive(Default)]
pub struct Reached(RwLock<BTreeMap<String, Reach>>);

impl Reached {
    pub fn set(&self, robot: &str, reach: Option<Reach>) {
        let mut reached = self.0.write();
        match reach {
            Some(reach) => reached.insert(robot.to_owned(), reach),
            None => reached.remove(robot),
        };
    }

    /// Nobody can be reached any more.
    pub fn clear(&self) {
        self.0.write().clear();
    }

    /// # Errors
    /// It is not there.
    pub fn get(&self, robot: &str) -> Result<Reach, ControlError> {
        self.0.read().get(robot).cloned().ok_or_else(away)
    }

    /// The rooms of all robots that are there.
    pub fn rooms(&self) -> Vec<Room> {
        let all: Vec<Arc<Vec<Room>>> = {
            let reached = self.0.read();
            reached.values().map(|reach| reach.rooms.clone()).collect()
        };
        all.iter().flat_map(|rooms| rooms.iter().cloned()).collect()
    }
}

/// What one thing of a robot does when somebody asks it for something.
#[derive(Debug, Clone)]
pub enum Does {
    /// The robot itself.
    Clean,
    /// Take one of the words it knows.
    Choose(fn(String) -> Order),
    Press(Order),
    Carpet,
    Quiet,
    QuietFrom,
    QuietUntil,
}

impl PartialEq for Does {
    /// Two choices are told apart by what they make of a word.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Press(one), Self::Press(other)) => one == other,
            (Self::Choose(one), Self::Choose(other)) => one(String::new()) == other(String::new()),
            (one, other) => std::mem::discriminant(one) == std::mem::discriminant(other),
        }
    }
}

impl Eq for Does {}

/// The [`Control`] of one thing of a robot.
pub struct Handle {
    pub reached: Arc<Reached>,
    /// What the home knows the robot by.
    pub robot: String,
    pub does: Does,
    /// In which time zone somebody means a time.
    pub clock: Clock,
}

impl Handle {
    /// What `command` is for the robot.
    fn order(&self, command: Command, can: &Can) -> Result<Order, ControlError> {
        let utc = |time: Time| {
            let minutes = u16::from(time.hour()) * 60 + u16::from(time.minute());
            shifted(
                minutes,
                -i32::from(self.clock.now().offset().whole_minutes()),
            )
        };
        Ok(match (&self.does, command) {
            (Does::Clean, Command::Vacuum(command)) => match command {
                Vacuum::Start => Order::Start,
                Vacuum::Pause => Order::Pause,
                Vacuum::Stop => Order::Stop,
                Vacuum::ReturnToBase => Order::Home,
                Vacuum::Locate => Order::Locate,
                Vacuum::FanSpeed(word) if can.fan.contains(&word) => Order::Fan(word),
                Vacuum::FanSpeed(_) => {
                    let known = can.fan.join("`, `");
                    let why = format!("the robot vacuum takes `{known}` for `fan_speed`");
                    return Err(ControlError::Unsuitable(why));
                }
                // It has not said that it can.
                Vacuum::CleanSpot => return Err(ControlError::NotSupported),
            },
            (Does::Choose(order), Command::Select(word)) => order(word),
            (Does::Press(order), Command::Press) => order.clone(),
            (Does::Carpet, Command::TurnOn(_)) => Order::Carpet(true),
            (Does::Carpet, Command::TurnOff(_)) => Order::Carpet(false),
            (Does::Quiet, Command::TurnOn(_)) => Order::Quiet(ChangeOfQuiet::On(true)),
            (Does::Quiet, Command::TurnOff(_)) => Order::Quiet(ChangeOfQuiet::On(false)),
            (Does::QuietFrom, Command::Time(time)) => Order::Quiet(ChangeOfQuiet::From(utc(time))),
            (Does::QuietUntil, Command::Time(time)) => {
                Order::Quiet(ChangeOfQuiet::Until(utc(time)))
            }
            _ => return Err(ControlError::NotSupported),
        })
    }
}

impl Control for Handle {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let reach = self.reached.get(&self.robot)?;
            let order = self.order(command, &reach.can)?;
            reach.way.send(&order).await
        })
    }
}
