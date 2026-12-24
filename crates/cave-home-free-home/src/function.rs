// SPDX-License-Identifier: Apache-2.0
// Portions of local-abbfreeathome (MIT): copyright 2024 Adam Kingsley
// Copyright 2026 cave-home contributors
//! free@home function IDs.
//!
//! A *function* describes what a channel **is** — a switch actuator, a dimmer,
//! a blind actuator, a room-temperature controller, a scene. Busch-Jaeger
//! publishes these as 16-bit "function IDs" (the `functionID` field in the
//! System Access Point's device tree). cave-home models a curated set of the
//! documented IDs: the ones a Phase-1 household actually controls. The numeric
//! values are protocol-stable identifiers, pinned here so the device tree maps
//! straight onto a typed [`Function`].
//!
//! Several IDs can mean one function: a dimmer in a rail-mounted unit has
//! another one than a dimmer in the wall. Which IDs belong together was read in
//! `local-abbfreeathome` (MIT, `src/abbfreeathome/const.py` and
//! `bin/function.py`, <https://github.com/kingsleyadam/local-abbfreeathome>).
//! The others (colours, media, energy, access control, …) are not known here.

use crate::mapping::DeviceKind;

/// A curated set of documented free@home function IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Function {
    /// Binary on/off actuator — a light or a socket.
    SwitchActuator = 0x0007,
    /// Dimming actuator — a brightness-controllable light.
    DimmingActuator = 0x0012,
    /// A dimmer for lamps whose white can be warm or cold.
    ColorTemperatureActuator = 0x0040,
    /// A blind with slats that can be turned.
    ShutterActuator = 0x0009,
    /// A roller shutter or another blind without slats.
    BlindActuator = 0x0061,
    /// Attic / roof-window actuator (same control surface as a blind).
    AtticBlindActuator = 0x0062,
    /// An awning. It counts the other way round: at 100 % it is out.
    AwningActuator = 0x0063,
    /// Room-temperature controller (a thermostat).
    RoomTemperatureController = 0x0023,
    /// A thermostat on a radiator, which can only heat.
    RadiatorThermostat = 0x003e,
    /// Says whether somebody moves, and often how bright it is.
    MovementDetector = 0x0011,
    /// Says whether a window or a door is open.
    WindowDoorSensor = 0x000f,
    /// How bright it is outside.
    BrightnessSensor = 0x0041,
    /// Whether it rains.
    RainSensor = 0x0042,
    /// How warm it is outside.
    TemperatureSensor = 0x0043,
    /// How fast the wind is.
    WindSensor = 0x0044,
    /// A smoke detector.
    SmokeDetector = 0x007d,
    /// A carbon monoxide detector.
    CarbonMonoxideSensor = 0x007e,
    /// Opens a door of the door entry system.
    DoorOpener = 0x001a,
    /// Somebody rings at the door.
    DoorRinging = 0x001f,
    /// Starts something, with nothing to say about how it is.
    Trigger = 0x0045,
    /// A scene — a saved set of device states activated as one.
    Scene = 0x4800,
    /// The valve of a floor heating or a radiator.
    HeatingActuator = 0x0027,
    /// The valve of a cooling.
    CoolingActuator = 0x0024,
    /// One valve for heating and one for cooling.
    HeatingCoolingActuator = 0x0029,
    /// Measures how good the air is.
    AirQualitySensor = 0x00bd,
    /// A wall switch for on and off.
    SwitchSensor = 0x0000,
    /// A wall switch that dims while it is held.
    DimmingSensor = 0x0001,
    /// A wall switch for blinds.
    BlindSensor = 0x0003,
    /// A push button for a light that goes out by itself.
    StaircaseLightSensor = 0x0004,
}

impl Function {
    /// The protocol function ID as exposed in the device tree.
    #[must_use]
    pub const fn id(self) -> u16 {
        self as u16
    }

    /// Map a numeric function ID from the device tree to a [`Function`].
    #[must_use]
    pub const fn from_id(id: u16) -> Option<Self> {
        match id {
            0x0007 | 0x00f0 | 0x1802 | 0x1830..=0x1832 => Some(Self::SwitchActuator),
            0x0012 | 0x1810..=0x1812 | 0x1818 | 0x1819 => Some(Self::DimmingActuator),
            0x0040 => Some(Self::ColorTemperatureActuator),
            0x0009 | 0x1820 => Some(Self::ShutterActuator),
            0x0061 | 0x1821 | 0x1822 | 0x1825 | 0x1828 => Some(Self::BlindActuator),
            0x0062 => Some(Self::AtticBlindActuator),
            0x0063 | 0x1823 => Some(Self::AwningActuator),
            0x000a | 0x0023 | 0x00c1 | 0x00e4 | 0x00e5 | 0x0118 => {
                Some(Self::RoomTemperatureController)
            }
            0x003e | 0x1c00 => Some(Self::RadiatorThermostat),
            0x0011 | 0x1090 | 0x1099 => Some(Self::MovementDetector),
            0x000f | 0x0064 => Some(Self::WindowDoorSensor),
            0x0041 => Some(Self::BrightnessSensor),
            0x0042 => Some(Self::RainSensor),
            0x0043 => Some(Self::TemperatureSensor),
            0x0044 => Some(Self::WindSensor),
            0x007d => Some(Self::SmokeDetector),
            0x007e => Some(Self::CarbonMonoxideSensor),
            0x001a => Some(Self::DoorOpener),
            0x001e | 0x001f | 0x0072 => Some(Self::DoorRinging),
            0x0045 => Some(Self::Trigger),
            0x4800..=0x4804 => Some(Self::Scene),
            0x0027 | 0x00e6 => Some(Self::HeatingActuator),
            0x0024 | 0x00e8 => Some(Self::CoolingActuator),
            0x0029 | 0x00ea => Some(Self::HeatingCoolingActuator),
            0x00bd | 0x00f3 | 0x0110 => Some(Self::AirQualitySensor),
            0x0000 | 0x005c | 0x1000..=0x1002 | 0x1008..=0x100c | 0x100f => {
                Some(Self::SwitchSensor)
            }
            0x0001 | 0x1010..=0x101f => Some(Self::DimmingSensor),
            0x0003 | 0x1040..=0x1042 | 0x1047..=0x104b | 0x104f => Some(Self::BlindSensor),
            0x0004 | 0x0034 | 0x00d8 | 0x00f8 | 0x1020..=0x102f | 0x1204 | 0x1205 => {
                Some(Self::StaircaseLightSensor)
            }
            _ => None,
        }
    }

    /// The cave-home device kind this function projects onto. This is the
    /// single point where a free@home function becomes a uniform hub device.
    #[must_use]
    pub const fn device_kind(self) -> DeviceKind {
        match self {
            Self::SwitchActuator => DeviceKind::Switch,
            Self::DimmingActuator | Self::ColorTemperatureActuator => DeviceKind::Light,
            Self::ShutterActuator
            | Self::BlindActuator
            | Self::AtticBlindActuator
            | Self::AwningActuator => DeviceKind::Cover,
            Self::RoomTemperatureController | Self::RadiatorThermostat => DeviceKind::Climate,
            Self::DoorOpener => DeviceKind::Lock,
            Self::Trigger => DeviceKind::Button,
            Self::Scene => DeviceKind::Scene,
            Self::HeatingActuator | Self::CoolingActuator | Self::HeatingCoolingActuator => {
                DeviceKind::Valve
            }
            Self::MovementDetector
            | Self::WindowDoorSensor
            | Self::BrightnessSensor
            | Self::RainSensor
            | Self::TemperatureSensor
            | Self::WindSensor
            | Self::SmokeDetector
            | Self::CarbonMonoxideSensor
            | Self::AirQualitySensor
            | Self::DoorRinging
            | Self::SwitchSensor
            | Self::DimmingSensor
            | Self::BlindSensor
            | Self::StaircaseLightSensor => DeviceKind::Sensor,
        }
    }

    /// Whether this function takes commands.
    ///
    /// A scene does not: it is started by a switch that is linked with it in
    /// the free@home app
    /// (<https://developer.eu.mybuildings.abb.com/fah_local/concepts>).
    #[must_use]
    pub const fn is_controllable(self) -> bool {
        !matches!(self.device_kind(), DeviceKind::Sensor | DeviceKind::Scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_ids_are_stable() {
        assert_eq!(Function::SwitchActuator.id(), 0x0007);
        assert_eq!(Function::DimmingActuator.id(), 0x0012);
        assert_eq!(Function::BlindActuator.id(), 0x0061);
        assert_eq!(Function::RoomTemperatureController.id(), 0x0023);
        assert_eq!(Function::Scene.id(), 0x4800);
    }

    #[test]
    fn from_id_round_trips_known_functions() {
        for f in [
            Function::SwitchActuator,
            Function::DimmingActuator,
            Function::BlindActuator,
            Function::AtticBlindActuator,
            Function::RoomTemperatureController,
            Function::Scene,
            Function::SwitchSensor,
        ] {
            assert_eq!(Function::from_id(f.id()), Some(f));
        }
    }

    #[test]
    fn from_id_unknown_is_none() {
        assert_eq!(Function::from_id(0xFFFF), None);
        assert_eq!(Function::from_id(0x1234), None);
    }

    #[test]
    fn device_kind_mapping() {
        assert_eq!(Function::SwitchActuator.device_kind(), DeviceKind::Switch);
        assert_eq!(Function::DimmingActuator.device_kind(), DeviceKind::Light);
        assert_eq!(Function::BlindActuator.device_kind(), DeviceKind::Cover);
        assert_eq!(
            Function::AtticBlindActuator.device_kind(),
            DeviceKind::Cover
        );
        assert_eq!(
            Function::RoomTemperatureController.device_kind(),
            DeviceKind::Climate
        );
        assert_eq!(Function::Scene.device_kind(), DeviceKind::Scene);
        assert_eq!(Function::SwitchSensor.device_kind(), DeviceKind::Sensor);
    }

    #[test]
    fn controllability() {
        assert!(Function::DimmingActuator.is_controllable());
        assert!(!Function::Scene.is_controllable());
        assert!(!Function::SwitchSensor.is_controllable());
    }
}
