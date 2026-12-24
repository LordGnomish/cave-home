// SPDX-License-Identifier: Apache-2.0
//! The commands of Z-Wave: a class, a number within it, and a body.
//!
//! [`Command::decode`] reads what a device says, [`Command::encode`] writes what
//! the home says. Every class has a file of its own. Nothing panics at octets
//! that make no sense; they are a [`ZwaveError`].
//!
//! Numbers, layouts and what is done with values that have no meaning follow
//! node-zwave-js 15.34.1 (MIT, Copyright (c) 2018-2024 `AlCalzone`), package
//! `@zwave-js/cc`; `tests/like_the_original.rs` plays the same frames through
//! both.

mod color;
mod device;
mod meter;
mod sensor;
mod state;
mod switch;
mod thermostat;
mod value;
mod wire;

#[cfg(test)]
mod tests;

pub use color::ColorSwitch;
pub use device::{
    BATTERY_LOW, Battery, Charging, Condition, Configuration, Event, Notification, Replace, Setting,
};
pub use meter::{Before, Meter, MeterReading, Rate};
pub use sensor::{BinarySensor, MultilevelSensor};
pub use state::{Change, Duration, Report, State};
pub use switch::{Basic, BinarySwitch, MultilevelSwitch};
pub use thermostat::{Mode, ThermostatMode, ThermostatModes, ThermostatSetpoint};

use crate::error::{ZwaveError, ZwaveResult};
use wire::Body;

/// The Command Classes this crate reads and writes.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum CommandClass {
    /// Basic CC (0x20) — the lowest-common-denominator on/off/level.
    Basic,
    /// Binary Switch CC (0x25) — on/off actuators.
    BinarySwitch,
    /// Multilevel Switch CC (0x26) — dimmers / motors with a 0–99 level.
    MultilevelSwitch,
    /// Binary Sensor CC (0x30) — yes/no sensors.
    BinarySensor,
    /// Multilevel Sensor CC (0x31) — measured numbers (temperature, …).
    MultilevelSensor,
    /// Configuration CC (0x70) — device parameters.
    Configuration,
    /// Notification CC (0x71) — event reports (smoke, motion, …).
    Notification,
    /// Battery CC (0x80) — battery level.
    Battery,
    /// Color Switch CC (0x33) — multi-component colour lights.
    ColorSwitch,
    /// Meter CC (0x32) — accumulated energy / power meters.
    Meter,
    /// Thermostat Setpoint CC (0x43) — target temperatures.
    ThermostatSetpoint,
    /// Thermostat Mode CC (0x40) — heating/cooling mode selection.
    ThermostatMode,
}

impl CommandClass {
    /// Map an id byte to a [`CommandClass`], if cave-home models it.
    #[must_use]
    pub const fn from_u8(id: u8) -> Option<Self> {
        match id {
            0x20 => Some(Self::Basic),
            0x25 => Some(Self::BinarySwitch),
            0x26 => Some(Self::MultilevelSwitch),
            0x30 => Some(Self::BinarySensor),
            0x31 => Some(Self::MultilevelSensor),
            0x32 => Some(Self::Meter),
            0x33 => Some(Self::ColorSwitch),
            0x40 => Some(Self::ThermostatMode),
            0x43 => Some(Self::ThermostatSetpoint),
            0x70 => Some(Self::Configuration),
            0x71 => Some(Self::Notification),
            0x80 => Some(Self::Battery),
            _ => None,
        }
    }

    /// The id byte for this Command Class.
    #[must_use]
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Basic => 0x20,
            Self::BinarySwitch => 0x25,
            Self::MultilevelSwitch => 0x26,
            Self::BinarySensor => 0x30,
            Self::MultilevelSensor => 0x31,
            Self::Meter => 0x32,
            Self::ColorSwitch => 0x33,
            Self::ThermostatMode => 0x40,
            Self::ThermostatSetpoint => 0x43,
            Self::Configuration => 0x70,
            Self::Notification => 0x71,
            Self::Battery => 0x80,
        }
    }
}

/// Which way a level goes when it is changed for as long as a button is pressed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LevelChange {
    /// Brighter, or open.
    Up,
    /// Darker, or closed.
    Down,
}

impl LevelChange {
    const DOWN: u8 = 0x40;
    const IGNORE_START: u8 = 0x20;

    const fn read(control: u8) -> Self {
        if control & Self::DOWN == 0 {
            Self::Up
        } else {
            Self::Down
        }
    }

    const fn octet(self, ignore_start_level: bool) -> u8 {
        let direction = match self {
            Self::Up => 0,
            Self::Down => Self::DOWN,
        };
        if ignore_start_level {
            direction | Self::IGNORE_START
        } else {
            direction
        }
    }
}

/// The octet that means "on", or the level before it was switched off.
pub const SWITCH_ON: u8 = 0xFF;

/// One command.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Command {
    /// Basic (0x20).
    Basic(Basic),
    /// Binary Switch (0x25).
    BinarySwitch(BinarySwitch),
    /// Multilevel Switch (0x26).
    MultilevelSwitch(MultilevelSwitch),
    /// Binary Sensor (0x30).
    BinarySensor(BinarySensor),
    /// Multilevel Sensor (0x31).
    MultilevelSensor(MultilevelSensor),
    /// Meter (0x32).
    Meter(Meter),
    /// Color Switch (0x33).
    ColorSwitch(ColorSwitch),
    /// Thermostat Mode (0x40).
    ThermostatMode(ThermostatModes),
    /// Thermostat Setpoint (0x43).
    ThermostatSetpoint(ThermostatSetpoint),
    /// Configuration (0x70).
    Configuration(Configuration),
    /// Notification (0x71).
    Notification(Notification),
    /// Battery (0x80).
    Battery(Battery),
}

impl Command {
    /// Read a command: class, number, body.
    ///
    /// # Errors
    /// - [`ZwaveError::Truncated`] if it ends too early.
    /// - [`ZwaveError::UnknownCommand`] for a class or a number this crate does
    ///   not know.
    /// - [`ZwaveError::OutOfRange`] or [`ZwaveError::BadValueSize`] for a body
    ///   that has no meaning.
    pub fn decode(payload: &[u8]) -> ZwaveResult<Self> {
        let [class, command, body @ ..] = payload else {
            return Err(ZwaveError::Truncated {
                need: 2,
                got: payload.len(),
            });
        };
        let command = *command;
        let class = CommandClass::from_u8(*class).ok_or(ZwaveError::UnknownCommand {
            command_class: *class,
            command,
        })?;
        let body = &mut Body::new(body);
        match class {
            CommandClass::Basic => Basic::read(command, body).map(Self::Basic),
            CommandClass::BinarySwitch => BinarySwitch::read(command, body).map(Self::BinarySwitch),
            CommandClass::MultilevelSwitch => {
                MultilevelSwitch::read(command, body).map(Self::MultilevelSwitch)
            }
            CommandClass::BinarySensor => BinarySensor::read(command, body).map(Self::BinarySensor),
            CommandClass::MultilevelSensor => {
                MultilevelSensor::read(command, body).map(Self::MultilevelSensor)
            }
            CommandClass::Meter => Meter::read(command, body).map(Self::Meter),
            CommandClass::ColorSwitch => ColorSwitch::read(command, body).map(Self::ColorSwitch),
            CommandClass::ThermostatMode => {
                ThermostatModes::read(command, body).map(Self::ThermostatMode)
            }
            CommandClass::ThermostatSetpoint => {
                ThermostatSetpoint::read(command, body).map(Self::ThermostatSetpoint)
            }
            CommandClass::Configuration => {
                Configuration::read(command, body).map(Self::Configuration)
            }
            CommandClass::Notification => Notification::read(command, body).map(Self::Notification),
            CommandClass::Battery => Battery::read(command, body).map(Self::Battery),
        }
    }

    /// The octets of the command.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut frame = vec![self.class().to_u8()];
        match self {
            Self::Basic(command) => command.write(&mut frame),
            Self::BinarySwitch(command) => command.write(&mut frame),
            Self::MultilevelSwitch(command) => command.write(&mut frame),
            Self::BinarySensor(command) => command.write(&mut frame),
            Self::MultilevelSensor(command) => command.write(&mut frame),
            Self::Meter(command) => command.write(&mut frame),
            Self::ColorSwitch(command) => command.write(&mut frame),
            Self::ThermostatMode(command) => command.write(&mut frame),
            Self::ThermostatSetpoint(command) => command.write(&mut frame),
            Self::Configuration(command) => command.write(&mut frame),
            Self::Notification(command) => command.write(&mut frame),
            Self::Battery(command) => command.write(&mut frame),
        }
        frame
    }

    /// The class of the command.
    #[must_use]
    pub const fn class(&self) -> CommandClass {
        match self {
            Self::Basic(_) => CommandClass::Basic,
            Self::BinarySwitch(_) => CommandClass::BinarySwitch,
            Self::MultilevelSwitch(_) => CommandClass::MultilevelSwitch,
            Self::BinarySensor(_) => CommandClass::BinarySensor,
            Self::MultilevelSensor(_) => CommandClass::MultilevelSensor,
            Self::Meter(_) => CommandClass::Meter,
            Self::ColorSwitch(_) => CommandClass::ColorSwitch,
            Self::ThermostatMode(_) => CommandClass::ThermostatMode,
            Self::ThermostatSetpoint(_) => CommandClass::ThermostatSetpoint,
            Self::Configuration(_) => CommandClass::Configuration,
            Self::Notification(_) => CommandClass::Notification,
            Self::Battery(_) => CommandClass::Battery,
        }
    }
}

const fn unknown(class: CommandClass, command: u8) -> ZwaveError {
    ZwaveError::UnknownCommand {
        command_class: class.to_u8(),
        command,
    }
}

fn out_of_range(field: &'static str, value: u8) -> ZwaveError {
    ZwaveError::OutOfRange {
        field,
        value: u32::from(value),
    }
}
