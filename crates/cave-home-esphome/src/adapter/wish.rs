// SPDX-License-Identifier: Apache-2.0
//! What a home can want of a thing that a device does.
//!
//! The hub has commands for lights, switches and covers
//! ([`cave_home_hub::Command`]). What locks, blows or heats needs more.

use cave_home_hub::command::{Cover, TurnOff, TurnOn};

/// What is wanted. The words are those of the services of Home Assistant.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    TurnOn(TurnOn),
    TurnOff(TurnOff),
    Toggle,
    Cover(Cover),
    Lock(LockWish, Option<String>),
    Climate(ClimateWish),
    Fan(FanWish),
    Press,
    SetValue(f64),
    Select(SelectWish),
}

impl Wish {
    /// On, and nothing more is said about it.
    pub fn on() -> Self {
        Self::TurnOn(TurnOn::default())
    }

    pub fn off() -> Self {
        Self::TurnOff(TurnOff::default())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockWish {
    Lock,
    Unlock,
    /// Pull the latch as well.
    Open,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClimateWish {
    Mode(String),
    Temperature {
        mode: Option<String>,
        target: Option<f64>,
        low: Option<f64>,
        high: Option<f64>,
    },
    Humidity(i32),
    Fan(String),
    Preset(String),
    Swing(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FanWish {
    TurnOn {
        percentage: Option<u8>,
        preset: Option<String>,
    },
    Percentage(u8),
    /// Faster by so many percent, or by one step.
    Faster(Option<u8>),
    Slower(Option<u8>),
    Oscillate(bool),
    Direction(String),
    Preset(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectWish {
    Option(String),
    First,
    Last,
    /// The next one, and with `true` the first one behind the last.
    Next(bool),
    Previous(bool),
}
