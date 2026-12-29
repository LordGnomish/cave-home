// SPDX-License-Identifier: Apache-2.0
// Portions of node-zwave-js (MIT): copyright 2018-2024 AlCalzone
//! What sets a thermostat: Thermostat Mode and Thermostat Setpoint.

use super::{CommandClass, unknown};
use crate::error::{ZwaveError, ZwaveResult};
use crate::sensor_decode::{self, FixedPoint};
use crate::wire::{Body, mask_of, numbers_of};

/// What a thermostat does. The numbers 14 and 16 to 30 have no meaning.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThermostatMode {
    /// Heating and cooling both off.
    Off,
    /// Heat to the heating setpoint.
    Heat,
    /// Cool to the cooling setpoint.
    Cool,
    /// Heat or cool, whichever is needed.
    Auto,
    /// Heat with the second heater, when the heat pump is not enough.
    Auxiliary,
    /// Go on with what it did before it was off.
    Resume,
    /// Only the fan.
    Fan,
    /// Heat with the furnace.
    Furnace,
    /// Dry the air.
    Dry,
    /// Make the air moist.
    Moist,
    /// Heat or cool to a setpoint of its own.
    AutoChangeover,
    /// Heat, but save energy.
    EnergySaveHeat,
    /// Cool, but save energy.
    EnergySaveCool,
    /// Nobody is at home.
    Away,
    /// As fast as it can.
    FullPower,
    /// Something only the maker knows.
    ManufacturerSpecific,
}

impl ThermostatMode {
    const ALL: [Self; 16] = [
        Self::Off,
        Self::Heat,
        Self::Cool,
        Self::Auto,
        Self::Auxiliary,
        Self::Resume,
        Self::Fan,
        Self::Furnace,
        Self::Dry,
        Self::Moist,
        Self::AutoChangeover,
        Self::EnergySaveHeat,
        Self::EnergySaveCool,
        Self::Away,
        Self::FullPower,
        Self::ManufacturerSpecific,
    ];

    /// The mode for a number, if it has a meaning.
    #[must_use]
    pub fn from_u8(number: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.to_u8() == number)
    }

    /// The number of the mode.
    #[must_use]
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::FullPower => 0x0F,
            Self::ManufacturerSpecific => 0x1F,
            // The others are counted from zero.
            _ => self as u8,
        }
    }
}

/// A mode, and what the maker of the device adds to a mode of its own.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Mode {
    /// The mode.
    pub mode: ThermostatMode,
    /// Up to 7 octets for [`ThermostatMode::ManufacturerSpecific`], and none
    /// for every other.
    pub manufacturer_data: Vec<u8>,
}

impl From<ThermostatMode> for Mode {
    fn from(mode: ThermostatMode) -> Self {
        Self {
            mode,
            manufacturer_data: Vec::new(),
        }
    }
}

impl Mode {
    fn read(body: &mut Body<'_>) -> ZwaveResult<Self> {
        let first = body.octet()?;
        let number = first & 0x1F;
        let mode = ThermostatMode::from_u8(number)
            .ok_or_else(|| super::out_of_range("thermostat_mode", number))?;
        let count = match mode {
            ThermostatMode::ManufacturerSpecific => usize::from(first >> 5),
            _ => 0,
        };
        Ok(Self {
            mode,
            manufacturer_data: body.octets(count)?.to_vec(),
        })
    }

    fn write(&self, frame: &mut Vec<u8>) {
        let place = frame.len();
        frame.push(self.mode.to_u8());
        if self.mode == ThermostatMode::ManufacturerSpecific {
            for octet in self.manufacturer_data.iter().take(7) {
                frame[place] += 1 << 5;
                frame.push(*octet);
            }
        }
    }
}

/// Thermostat Mode (0x40).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ThermostatModes {
    /// Do this from now on.
    Set(Mode),
    /// What are you doing?
    Get,
    /// This is what it does.
    Report(Mode),
    /// What can you do?
    SupportedGet,
    /// It can do this. The numbers are those of [`ThermostatMode`]; a device
    /// may name some that have no meaning.
    SupportedReport(Vec<u8>),
}

impl ThermostatModes {
    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x01 => Mode::read(body).map(Self::Set),
            0x02 => Ok(Self::Get),
            0x03 => Mode::read(body).map(Self::Report),
            0x04 => Ok(Self::SupportedGet),
            0x05 => Ok(Self::SupportedReport(numbers_of(body.rest(), 0))),
            _ => Err(unknown(CommandClass::ThermostatMode, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::Set(mode) => {
                frame.push(0x01);
                mode.write(frame);
            }
            Self::Get => frame.push(0x02),
            Self::Report(mode) => {
                frame.push(0x03);
                mode.write(frame);
            }
            Self::SupportedGet => frame.push(0x04),
            Self::SupportedReport(modes) => {
                frame.push(0x05);
                frame.extend(mask_of(modes, 0));
            }
        }
    }
}

/// Thermostat Setpoint (0x43): the temperatures it is set to, one for each
/// kind.
///
/// The kinds: 1 heating, 2 cooling, 7 furnace, 8 dry air, 9 moist air, 10
/// heating or cooling, 11 and 12 the two saving energy, 13 and 14 the two while
/// nobody is at home, 15 full power. The scales: 0 Celsius, 1 Fahrenheit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ThermostatSetpoint {
    /// Go to this temperature.
    Set {
        /// The kind.
        setpoint_type: u8,
        /// The temperature.
        value: FixedPoint,
    },
    /// Which temperature is it for this kind?
    Get(u8),
    /// This is the temperature.
    Report {
        /// The kind.
        setpoint_type: u8,
        /// The temperature.
        value: FixedPoint,
    },
    /// The device does not have the kind it was asked for.
    ReportNone,
    /// Which kinds do you have?
    SupportedGet,
    /// It has these kinds.
    SupportedReport(Vec<u8>),
    /// From where to where does this kind go?
    CapabilitiesGet(u8),
    /// It goes from here to there.
    CapabilitiesReport {
        /// The kind.
        setpoint_type: u8,
        /// The lowest temperature.
        least: FixedPoint,
        /// The highest.
        most: FixedPoint,
    },
}

/// The kinds in the order of their bits in a supported report, as node-zwave-js
/// reads them. The first bit has no kind.
const KINDS: [u8; 12] = [0, 1, 2, 7, 8, 9, 10, 11, 12, 13, 14, 15];

impl ThermostatSetpoint {
    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x01 => Ok(Self::Set {
                setpoint_type: body.octet()? & 0x0F,
                value: sensor_decode::decode(body.rest())?,
            }),
            0x02 => Ok(Self::Get(body.octet()? & 0x0F)),
            0x03 => match body.octet()? & 0x0F {
                0 => Ok(Self::ReportNone),
                setpoint_type => Ok(Self::Report {
                    setpoint_type,
                    value: sensor_decode::decode(body.rest())?,
                }),
            },
            0x04 => Ok(Self::SupportedGet),
            0x05 => {
                let kinds: Vec<u8> = numbers_of(body.some()?, 0)
                    .into_iter()
                    .filter_map(|place| KINDS.get(usize::from(place)).copied())
                    .filter(|kind| *kind != 0)
                    .collect();
                if kinds.is_empty() {
                    return Err(ZwaveError::OutOfRange {
                        field: "setpoint_types",
                        value: 0,
                    });
                }
                Ok(Self::SupportedReport(kinds))
            }
            0x09 => Ok(Self::CapabilitiesGet(body.octet()? & 0x0F)),
            0x0A => {
                let setpoint_type = body.octet()?;
                let least = sensor_decode::decode(body.rest())?;
                body.octets(1 + usize::from(least.size()))?;
                Ok(Self::CapabilitiesReport {
                    setpoint_type,
                    least,
                    most: sensor_decode::decode(body.rest())?,
                })
            }
            _ => Err(unknown(CommandClass::ThermostatSetpoint, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::Set {
                setpoint_type,
                value,
            } => {
                frame.extend([0x01, setpoint_type & 0x0F]);
                value.write(frame);
            }
            Self::Get(setpoint_type) => frame.extend([0x02, setpoint_type & 0x0F]),
            Self::Report {
                setpoint_type,
                value,
            } => {
                frame.extend([0x03, setpoint_type & 0x0F]);
                value.write(frame);
            }
            Self::ReportNone => frame.extend([0x03, 0, 0x01, 0]),
            Self::SupportedGet => frame.push(0x04),
            Self::SupportedReport(kinds) => {
                let places: Vec<u8> = (0..)
                    .zip(KINDS)
                    .filter_map(|(place, kind)| kinds.contains(&kind).then_some(place))
                    .collect();
                frame.push(0x05);
                frame.extend(mask_of(&places, 0));
            }
            Self::CapabilitiesGet(setpoint_type) => frame.extend([0x09, setpoint_type & 0x0F]),
            Self::CapabilitiesReport {
                setpoint_type,
                least,
                most,
            } => {
                frame.extend([0x0A, *setpoint_type]);
                least.write(frame);
                most.write(frame);
            }
        }
    }
}
