// SPDX-License-Identifier: Apache-2.0
// Portions of local-abbfreeathome (MIT): copyright 2024 Adam Kingsley
// Copyright 2026 cave-home contributors
//! free@home pairing IDs — the *role* of a datapoint.
//!
//! A channel carries several datapoints; each is tagged with a "pairing ID"
//! (the `pairingID` field in the System Access Point's device tree) that says
//! what the datapoint *means*: the switch on/off input, the brightness-state
//! output, the temperature setpoint input, the move-up/down input, etc. These
//! IDs are Busch-Jaeger protocol constants, pinned here. They are those of the
//! public documentation
//! (<https://developer.eu.mybuildings.abb.com/fah_local/samples>) and, where it
//! names none, of `local-abbfreeathome` (MIT,
//! `src/abbfreeathome/bin/pairing.py` and `channels/`).
//!
//! Each role also declares the [`ValueShape`] it carries — boolean, percentage
//! temperature or another number — which the [`crate::command`] layer uses to validate a
//! control value before it is encoded for the wire.

use crate::value::{Value, ValueError};

/// The shape of value a pairing role carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueShape {
    /// Boolean (`"0"`/`"1"`).
    Bool,
    /// Percentage `0..=100`.
    Percent,
    /// Temperature in degrees Celsius.
    Temperature,
    /// Another number, which is only reported and never written.
    Number,
}

/// A curated set of documented free@home pairing IDs (Phase-1 roles).
///
/// The numeric values are protocol-stable and match what the System Access
/// Point returns in its device tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Pairing {
    /// Switch on/off — **input** of an actuator, **output** of a wall switch.
    SwitchOnOff = 0x0001,
    /// Start or stop something that ends by itself: a door opener, a bell.
    TimedStartStop = 0x0002,
    /// Whether somebody moves.
    TimedMovement = 0x0006,
    /// A wall switch that is held to dim: 9 brighter, 1 darker, 8 and 0 let go.
    RelativeDimming = 0x0010,
    /// Absolute brightness setpoint — **input**.
    SetBrightness = 0x0011,
    /// How cold the white of a lamp is to be — **input**: 0 is the warmest it can.
    SetColorTemperature = 0x0016,
    /// Move up / down (`0` up/open, `1` down/close).
    MoveUpDown = 0x0020,
    /// Stop a blind that moves, or move it by one step.
    StopStep = 0x0021,
    /// Absolute blind position setpoint — **input**. 0 is open.
    SetBlindPosition = 0x0023,
    /// How far the slats are to be turned — **input**. 0 is open.
    SetSlatPosition = 0x0024,
    /// The wind is stronger than the limit set in the app.
    WindAlarm = 0x0025,
    /// It is colder than the limit set in the app.
    FrostAlarm = 0x0026,
    /// It rains.
    RainAlarm = 0x0027,
    /// How a window stands: 0 closed, 33 tilted, 100 open.
    WindowDoorPosition = 0x0029,
    /// How much a thermostat heats, and how far a valve is to be open — **input**.
    HeatingValue = 0x0030,
    /// The same for cooling.
    CoolingValue = 0x0032,
    /// The temperature a thermostat aims at — **output**.
    TargetTemperature = 0x0033,
    /// Whether a window or a door is open.
    WindowDoor = 0x0035,
    /// How a thermostat works, one bit for each thing: 4 eco, 32 heats (not cools), 64 rests.
    StateIndication = 0x0036,
    /// Whether a thermostat is on — **output**.
    ControllerOnOff = 0x0038,
    /// Have a thermostat save energy — **input**.
    EcoOnOff = 0x003a,
    /// Switch a thermostat on or off — **input**.
    ControllerOnOffRequest = 0x0042,
    /// Reported on/off state — **output**.
    InfoOnOff = 0x0100,
    /// Reported actual brightness — **output**.
    InfoBrightness = 0x0110,
    /// Reported white: 0 is the warmest of the lamp, 100 the coldest.
    InfoColorTemperature = 0x0118,
    /// How a blind moves: 0 and 1 not, 2 up, 3 down.
    InfoMove = 0x0120,
    /// Reported blind position — **output**. 0 is open.
    InfoBlindPosition = 0x0121,
    /// Reported position of the slats — **output**. 0 is open.
    InfoSlatPosition = 0x0122,
    /// Measured room temperature — **output**.
    InfoCurrentTemperature = 0x0130,
    /// How far the valve of a heating is open — **output**.
    InfoHeatingValue = 0x0131,
    /// The same for cooling — **output**.
    InfoCoolingValue = 0x0132,
    /// Target room temperature — **input**.
    SetTargetTemperature = 0x0140,
    /// Whether a radiator heats.
    HeatingActive = 0x014b,
    /// How much heat a radiator asks for.
    HeatingDemand = 0x014d,
    /// How humid the air is.
    Humidity = 0x0151,
    /// A smoke detector has found smoke.
    FireAlarm = 0x02c3,
    /// A detector has found carbon monoxide.
    CarbonMonoxideAlarm = 0x02c4,
    /// How warm it is outside.
    OutdoorTemperature = 0x0400,
    /// How strong the wind is, in Beaufort.
    WindForce = 0x0401,
    /// It is brighter than the limit set in the app.
    BrightnessAlarm = 0x0402,
    /// How bright it is, in lux.
    BrightnessLevel = 0x0403,
    /// How fast the wind is, in metres per second.
    WindSpeed = 0x0404,
    /// How much carbon dioxide is in the air, in ppm.
    CarbonDioxide = 0x061b,
    /// How many volatile organic compounds are in the air, as an index.
    VocIndex = 0x0622,
    /// There is more carbon dioxide than there should be.
    CarbonDioxideAlarm = 0x0628,
    /// There are more volatile organic compounds than there should be.
    VocAlarm = 0x0629,
}

impl Pairing {
    /// The protocol pairing ID as exposed in the device tree.
    #[must_use]
    pub const fn id(self) -> u16 {
        self as u16
    }

    /// Map a numeric pairing ID to a [`Pairing`].
    #[must_use]
    pub const fn from_id(id: u16) -> Option<Self> {
        match id {
            0x0001 => Some(Self::SwitchOnOff),
            0x0002 => Some(Self::TimedStartStop),
            0x0006 => Some(Self::TimedMovement),
            0x0010 => Some(Self::RelativeDimming),
            0x0011 => Some(Self::SetBrightness),
            0x0016 => Some(Self::SetColorTemperature),
            0x0020 => Some(Self::MoveUpDown),
            0x0021 => Some(Self::StopStep),
            0x0023 => Some(Self::SetBlindPosition),
            0x0024 => Some(Self::SetSlatPosition),
            0x0025 => Some(Self::WindAlarm),
            0x0026 => Some(Self::FrostAlarm),
            0x0027 => Some(Self::RainAlarm),
            0x0029 => Some(Self::WindowDoorPosition),
            0x0030 => Some(Self::HeatingValue),
            0x0032 => Some(Self::CoolingValue),
            0x0033 => Some(Self::TargetTemperature),
            0x0035 => Some(Self::WindowDoor),
            0x0036 => Some(Self::StateIndication),
            0x0038 => Some(Self::ControllerOnOff),
            0x003a => Some(Self::EcoOnOff),
            0x0042 => Some(Self::ControllerOnOffRequest),
            0x0100 => Some(Self::InfoOnOff),
            0x0110 => Some(Self::InfoBrightness),
            0x0118 => Some(Self::InfoColorTemperature),
            0x0120 => Some(Self::InfoMove),
            0x0121 => Some(Self::InfoBlindPosition),
            0x0122 => Some(Self::InfoSlatPosition),
            0x0130 => Some(Self::InfoCurrentTemperature),
            0x0131 => Some(Self::InfoHeatingValue),
            0x0132 => Some(Self::InfoCoolingValue),
            0x0140 => Some(Self::SetTargetTemperature),
            0x014b => Some(Self::HeatingActive),
            0x014d => Some(Self::HeatingDemand),
            0x0151 => Some(Self::Humidity),
            0x02c3 => Some(Self::FireAlarm),
            0x02c4 => Some(Self::CarbonMonoxideAlarm),
            0x0400 => Some(Self::OutdoorTemperature),
            0x0401 => Some(Self::WindForce),
            0x0402 => Some(Self::BrightnessAlarm),
            0x0403 => Some(Self::BrightnessLevel),
            0x0404 => Some(Self::WindSpeed),
            0x061b => Some(Self::CarbonDioxide),
            0x0622 => Some(Self::VocIndex),
            0x0628 => Some(Self::CarbonDioxideAlarm),
            0x0629 => Some(Self::VocAlarm),
            _ => None,
        }
    }

    /// The value shape this role carries.
    #[must_use]
    pub const fn value_shape(self) -> ValueShape {
        match self {
            Self::SwitchOnOff
            | Self::TimedStartStop
            | Self::TimedMovement
            | Self::MoveUpDown
            | Self::StopStep
            | Self::WindAlarm
            | Self::FrostAlarm
            | Self::RainAlarm
            | Self::WindowDoor
            | Self::ControllerOnOff
            | Self::EcoOnOff
            | Self::ControllerOnOffRequest
            | Self::InfoOnOff
            | Self::HeatingActive
            | Self::FireAlarm
            | Self::CarbonMonoxideAlarm
            | Self::BrightnessAlarm
            | Self::CarbonDioxideAlarm
            | Self::VocAlarm => ValueShape::Bool,
            Self::SetBrightness
            | Self::SetColorTemperature
            | Self::SetBlindPosition
            | Self::SetSlatPosition
            | Self::HeatingValue
            | Self::CoolingValue
            | Self::InfoBrightness
            | Self::InfoColorTemperature
            | Self::InfoBlindPosition
            | Self::InfoSlatPosition
            | Self::HeatingDemand
            | Self::InfoHeatingValue
            | Self::InfoCoolingValue
            | Self::Humidity => ValueShape::Percent,
            Self::TargetTemperature
            | Self::InfoCurrentTemperature
            | Self::SetTargetTemperature
            | Self::OutdoorTemperature => ValueShape::Temperature,
            Self::RelativeDimming
            | Self::WindowDoorPosition
            | Self::StateIndication
            | Self::InfoMove
            | Self::WindForce
            | Self::BrightnessLevel
            | Self::WindSpeed
            | Self::CarbonDioxide
            | Self::VocIndex => ValueShape::Number,
        }
    }

    /// Whether this role is a writable command target (an input datapoint).
    /// `Info…` roles are device-reported state and are read-only.
    #[must_use]
    pub const fn is_writable(self) -> bool {
        matches!(
            self,
            Self::SwitchOnOff
                | Self::TimedStartStop
                | Self::SetBrightness
                | Self::SetColorTemperature
                | Self::MoveUpDown
                | Self::StopStep
                | Self::SetBlindPosition
                | Self::SetSlatPosition
                | Self::HeatingValue
                | Self::CoolingValue
                | Self::EcoOnOff
                | Self::ControllerOnOffRequest
                | Self::SetTargetTemperature
        )
    }

    /// Check that a typed [`Value`] is acceptable for this role.
    ///
    /// # Errors
    /// Returns a [`ValueError`] describing the mismatch when the value's shape
    /// does not match the role's [`ValueShape`].
    pub const fn validate(self, value: &Value) -> Result<(), ValueError> {
        let ok = matches!(
            (self.value_shape(), value),
            (ValueShape::Bool, Value::Bool(_))
                | (ValueShape::Percent, Value::Percent(_))
                | (ValueShape::Temperature, Value::Temperature(_))
        );
        if ok {
            Ok(())
        } else {
            Err(match self.value_shape() {
                ValueShape::Bool => ValueError::NotABool,
                ValueShape::Percent => ValueError::NotAPercent,
                ValueShape::Temperature | ValueShape::Number => ValueError::NotANumber,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_ids_are_stable() {
        assert_eq!(Pairing::SwitchOnOff.id(), 0x0001);
        assert_eq!(Pairing::SetBrightness.id(), 0x0011);
        assert_eq!(Pairing::MoveUpDown.id(), 0x0020);
        assert_eq!(Pairing::SetTargetTemperature.id(), 0x0140);
    }

    #[test]
    fn from_id_round_trips() {
        for p in [
            Pairing::SwitchOnOff,
            Pairing::InfoOnOff,
            Pairing::SetBrightness,
            Pairing::InfoBrightness,
            Pairing::MoveUpDown,
            Pairing::SetBlindPosition,
            Pairing::InfoBlindPosition,
            Pairing::SetTargetTemperature,
            Pairing::InfoCurrentTemperature,
        ] {
            assert_eq!(Pairing::from_id(p.id()), Some(p));
        }
        assert_eq!(Pairing::from_id(0xABCD), None);
    }

    #[test]
    fn value_shapes_are_correct() {
        assert_eq!(Pairing::SwitchOnOff.value_shape(), ValueShape::Bool);
        assert_eq!(Pairing::SetBrightness.value_shape(), ValueShape::Percent);
        assert_eq!(
            Pairing::SetTargetTemperature.value_shape(),
            ValueShape::Temperature
        );
    }

    #[test]
    fn writability_split() {
        assert!(Pairing::SwitchOnOff.is_writable());
        assert!(Pairing::SetBrightness.is_writable());
        assert!(!Pairing::InfoOnOff.is_writable());
        assert!(!Pairing::InfoCurrentTemperature.is_writable());
    }

    #[test]
    fn validate_accepts_matching_shape() {
        assert!(Pairing::SwitchOnOff.validate(&Value::Bool(true)).is_ok());
        assert!(Pairing::SetBrightness.validate(&Value::Percent(50)).is_ok());
        assert!(
            Pairing::SetTargetTemperature
                .validate(&Value::Temperature(21.0))
                .is_ok()
        );
    }

    #[test]
    fn validate_rejects_mismatched_shape() {
        assert_eq!(
            Pairing::SwitchOnOff.validate(&Value::Percent(50)),
            Err(ValueError::NotABool)
        );
        assert_eq!(
            Pairing::SetBrightness.validate(&Value::Bool(true)),
            Err(ValueError::NotAPercent)
        );
        assert_eq!(
            Pairing::SetTargetTemperature.validate(&Value::Percent(50)),
            Err(ValueError::NotANumber)
        );
    }
}
