// SPDX-License-Identifier: Apache-2.0
//! The numbers of functions and datapoints, as the System Access Point sends
//! them (<https://developer.eu.mybuildings.abb.com/fah_local/samples>).

use cave_home_free_home::{DeviceKind, Function, Pairing, ValueShape};

#[test]
fn the_position_of_a_blind_is_datapoint_289() {
    assert_eq!(Pairing::InfoBlindPosition.id(), 289);
    assert_eq!(Pairing::from_id(289), Some(Pairing::InfoBlindPosition));
    assert_eq!(Pairing::from_id(133), None);
}

#[test]
fn a_function_has_several_numbers() {
    for (function, numbers) in [
        (Function::SwitchActuator, &[0x0007, 0x00f0, 0x1830][..]),
        (Function::DimmingActuator, &[0x0012, 0x1810, 0x1819]),
        (Function::ColorTemperatureActuator, &[0x0040]),
        (Function::ShutterActuator, &[0x0009, 0x1820]),
        (Function::BlindActuator, &[0x0061, 0x1821, 0x1822, 0x1828]),
        (Function::AtticBlindActuator, &[0x0062]),
        (Function::AwningActuator, &[0x0063, 0x1823]),
        (
            Function::RoomTemperatureController,
            &[0x000a, 0x0023, 0x00c1, 0x00e4, 0x00e5, 0x0118],
        ),
        (Function::RadiatorThermostat, &[0x003e, 0x1c00]),
        (Function::MovementDetector, &[0x0011, 0x1090, 0x1099]),
        (Function::WindowDoorSensor, &[0x000f, 0x0064]),
        (Function::BrightnessSensor, &[0x0041]),
        (Function::RainSensor, &[0x0042]),
        (Function::TemperatureSensor, &[0x0043]),
        (Function::WindSensor, &[0x0044]),
        (Function::SmokeDetector, &[0x007d]),
        (Function::CarbonMonoxideSensor, &[0x007e]),
        (Function::DoorOpener, &[0x001a]),
        (Function::DoorRinging, &[0x001f, 0x001e, 0x0072]),
        (Function::Trigger, &[0x0045]),
        (Function::SwitchSensor, &[0x0000, 0x1000, 0x1008]),
        (Function::DimmingSensor, &[0x0001, 0x1010, 0x101f]),
        (Function::BlindSensor, &[0x0003, 0x1040, 0x1048]),
        (Function::StaircaseLightSensor, &[0x0004, 0x1020, 0x1205]),
        (Function::Scene, &[0x4800, 0x4801, 0x4804]),
        (Function::HeatingActuator, &[0x0027, 0x00e6]),
        (Function::CoolingActuator, &[0x0024, 0x00e8]),
        (Function::HeatingCoolingActuator, &[0x0029, 0x00ea]),
        (Function::AirQualitySensor, &[0x00bd, 0x00f3, 0x0110]),
    ] {
        assert!(numbers.contains(&function.id()), "{function:?}");
        for number in numbers {
            assert_eq!(Function::from_id(*number), Some(function), "{number:#06x}");
        }
    }
}

/// The documentation says so: a scene is started by a switch that is linked
/// with it, not through this interface.
#[test]
fn a_scene_cannot_be_started_from_outside() {
    assert!(!Function::Scene.is_controllable());
    assert!(Function::Trigger.is_controllable());
    assert!(Function::DoorOpener.is_controllable());
    assert!(!Function::WindSensor.is_controllable());
}

#[test]
fn new_functions_have_a_kind() {
    for (function, kind) in [
        (Function::ShutterActuator, DeviceKind::Cover),
        (Function::AwningActuator, DeviceKind::Cover),
        (Function::RadiatorThermostat, DeviceKind::Climate),
        (Function::DoorOpener, DeviceKind::Lock),
        (Function::Trigger, DeviceKind::Button),
        (Function::RainSensor, DeviceKind::Sensor),
        (Function::AirQualitySensor, DeviceKind::Sensor),
        (Function::HeatingCoolingActuator, DeviceKind::Valve),
    ] {
        assert_eq!(function.device_kind(), kind);
    }
}

#[test]
fn datapoints_have_the_documented_numbers() {
    for (pairing, number, shape, is_written) in [
        (Pairing::TimedStartStop, 2, ValueShape::Bool, true),
        (Pairing::TimedMovement, 6, ValueShape::Bool, false),
        (Pairing::RelativeDimming, 16, ValueShape::Number, false),
        (Pairing::SetColorTemperature, 22, ValueShape::Percent, true),
        (Pairing::StopStep, 33, ValueShape::Bool, true),
        (Pairing::SetSlatPosition, 36, ValueShape::Percent, true),
        (Pairing::WindAlarm, 37, ValueShape::Bool, false),
        (Pairing::FrostAlarm, 38, ValueShape::Bool, false),
        (Pairing::RainAlarm, 39, ValueShape::Bool, false),
        (Pairing::WindowDoorPosition, 41, ValueShape::Number, false),
        (Pairing::HeatingValue, 48, ValueShape::Percent, true),
        (Pairing::CoolingValue, 50, ValueShape::Percent, true),
        (Pairing::InfoHeatingValue, 305, ValueShape::Percent, false),
        (Pairing::InfoCoolingValue, 306, ValueShape::Percent, false),
        (Pairing::Humidity, 337, ValueShape::Percent, false),
        (Pairing::CarbonDioxide, 1563, ValueShape::Number, false),
        (Pairing::VocIndex, 1570, ValueShape::Number, false),
        (Pairing::CarbonDioxideAlarm, 1576, ValueShape::Bool, false),
        (Pairing::VocAlarm, 1577, ValueShape::Bool, false),
        (
            Pairing::TargetTemperature,
            51,
            ValueShape::Temperature,
            false,
        ),
        (Pairing::WindowDoor, 53, ValueShape::Bool, false),
        (Pairing::StateIndication, 54, ValueShape::Number, false),
        (Pairing::ControllerOnOff, 56, ValueShape::Bool, false),
        (Pairing::EcoOnOff, 58, ValueShape::Bool, true),
        (Pairing::ControllerOnOffRequest, 66, ValueShape::Bool, true),
        (
            Pairing::InfoColorTemperature,
            280,
            ValueShape::Percent,
            false,
        ),
        (Pairing::InfoMove, 288, ValueShape::Number, false),
        (Pairing::InfoSlatPosition, 290, ValueShape::Percent, false),
        (Pairing::HeatingActive, 331, ValueShape::Bool, false),
        (Pairing::HeatingDemand, 333, ValueShape::Percent, false),
        (Pairing::FireAlarm, 707, ValueShape::Bool, false),
        (Pairing::CarbonMonoxideAlarm, 708, ValueShape::Bool, false),
        (
            Pairing::OutdoorTemperature,
            1024,
            ValueShape::Temperature,
            false,
        ),
        (Pairing::WindForce, 1025, ValueShape::Number, false),
        (Pairing::BrightnessAlarm, 1026, ValueShape::Bool, false),
        (Pairing::BrightnessLevel, 1027, ValueShape::Number, false),
        (Pairing::WindSpeed, 1028, ValueShape::Number, false),
    ] {
        assert_eq!(pairing.id(), number);
        assert_eq!(Pairing::from_id(number), Some(pairing));
        assert_eq!(pairing.value_shape(), shape, "{pairing:?}");
        assert_eq!(pairing.is_writable(), is_written, "{pairing:?}");
    }
}
