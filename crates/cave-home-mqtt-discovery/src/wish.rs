// SPDX-License-Identifier: Apache-2.0
//! What somebody can want of a thing.

use crate::colors::{HueSaturation, Rgb, Xy};
use cave_home_hub::command::{
    Alarm, Code, Fan, Humidifier, LawnMower, Siren, Vacuum, Valve, WaterHeater,
};
use thiserror::Error;
use time::{Date, OffsetDateTime, Time};

/// What somebody wants of a thing.
///
/// It is a command of the home ([`cave_home_hub::Command`]) in numbers and
/// texts that a device can be told.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    /// Switch on a light, a switch, or the heating as it was last.
    TurnOn(LightWish),
    /// Switch it off. A light can take some seconds for it, or flash.
    TurnOff {
        transition: Option<f64>,
        flash: Option<Flash>,
    },
    Open,
    Close,
    Stop,
    /// How far open, from 0 to 100.
    Position(u8),
    OpenTilt,
    CloseTilt,
    StopTilt,
    /// How far tilted, from 0 to 100.
    TiltPosition(u8),
    Lock {
        code: Option<Code>,
    },
    Unlock {
        code: Option<Code>,
    },
    /// Pull the latch of a door as well.
    Unlatch {
        code: Option<Code>,
    },
    /// The temperatures to be reached, in degrees Celsius.
    Temperature {
        target: Option<f64>,
        low: Option<f64>,
        high: Option<f64>,
        mode: Option<String>,
    },
    /// The relative humidity to be reached, in percent.
    Humidity(u8),
    Mode(String),
    Preset(String),
    FanMode(String),
    Swing(String),
    SwingHorizontal(String),
    Press,
    /// Have a scene.
    Activate,
    /// The value of a number.
    Value(f64),
    /// One of the options of a choice.
    Choose(String),
    Fan(Fan),
    Valve(Valve),
    Siren(Siren),
    Vacuum(Vacuum),
    LawnMower(LawnMower),
    Humidifier(Humidifier),
    WaterHeater(WaterHeater),
    Alarm {
        alarm: Alarm,
        code: Option<Code>,
    },
    /// What is to stand on it.
    Text(String),
    Date(Date),
    Time(Time),
    /// As the clocks of the home show it.
    DateTime(OffsetDateTime),
    /// Begin with the latest version of its program.
    Install,
}

/// How a light is to be when it is on. What is left out stays as it is.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LightWish {
    /// From 1 to 255.
    pub brightness: Option<u8>,
    pub kelvin: Option<u32>,
    pub color: Option<Color>,
    /// White next to its colors, from 1 to 255.
    pub white: Option<u8>,
    pub effect: Option<String>,
    /// In seconds.
    pub transition: Option<f64>,
    pub flash: Option<Flash>,
}

/// A color, in the form the light has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    /// Hue from 0 to 360 and saturation from 0 to 100.
    Hs(HueSaturation),
    Xy(Xy),
    Rgb(Rgb),
    Rgbw([u8; 4]),
    /// Red, green, blue, cold white and warm white.
    Rgbww([u8; 5]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flash {
    Short,
    Long,
}

/// Why a device was not asked.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AskError {
    /// It has no such function.
    #[error("the device cannot do that")]
    NotSupported,
    /// It has the function, and not this value for it.
    #[error("the device does not have this value")]
    Value,
    /// It wants a code, and it is another one.
    #[error("the code is not right")]
    Code,
    /// The device wants its commands put together in a way that is not
    /// possible for this one.
    #[error("the command could not be put together the way the device wants it")]
    Template,
    /// There is no way to it at the moment, for this reason.
    #[error("the device cannot be reached: {0}")]
    Unreachable(String),
}

impl Wish {
    /// Switch it off, as the device likes.
    pub const OFF: Self = Self::TurnOff {
        transition: None,
        flash: None,
    };
}
