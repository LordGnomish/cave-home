// SPDX-License-Identifier: Apache-2.0
//! What a command means to the home, without the words of Z-Wave.

use super::{
    BATTERY_LOW, Basic, Battery, BinarySensor, BinarySwitch, ColorSwitch, Command, Configuration,
    Meter, MeterReading, MultilevelSensor, MultilevelSwitch, Notification, Report, SWITCH_ON,
    State, ThermostatSetpoint,
};
use crate::sensor_decode::FixedPoint;
use crate::value::{Quantity, TemperatureUnit, Value};

impl Command {
    /// The value in the command, if there is one a home understands. A question
    /// has none.
    #[must_use]
    pub fn to_value(&self) -> Option<Value> {
        match self {
            Self::Basic(Basic::Set(level))
            | Self::MultilevelSwitch(MultilevelSwitch::Set { level, .. }) => ordered(*level),
            Self::Basic(Basic::Report(report))
            | Self::MultilevelSwitch(MultilevelSwitch::Report(report)) => {
                now(report).map(Value::Level)
            }
            Self::BinarySwitch(BinarySwitch::Report(report)) => now(report).map(Value::Bool),
            Self::BinarySwitch(BinarySwitch::Set { on, .. })
            | Self::BinarySensor(BinarySensor::Report { on, .. }) => Some(Value::Bool(*on)),
            Self::MultilevelSensor(MultilevelSensor::Report {
                sensor_type,
                reading,
            }) => Some(measured(*sensor_type, *reading)),
            Self::Meter(Meter::Report { reading, .. }) => Some(metered(reading)),
            Self::ThermostatSetpoint(
                ThermostatSetpoint::Set { value, .. } | ThermostatSetpoint::Report { value, .. },
            ) => Some(temperature(*value)),
            Self::ColorSwitch(command) => component(command),
            Self::Notification(Notification::Report {
                event: Some(event), ..
            }) => Some(Value::Notification {
                notification_type: event.notification_type,
                event: event.event,
            }),
            Self::Configuration(
                Configuration::Set {
                    parameter,
                    value: Some(value),
                }
                | Configuration::Report { parameter, value },
            ) => Some(Value::ConfigParam {
                parameter: u16::from(*parameter),
                value: value.value(),
            }),
            Self::Battery(Battery::Report { level, condition }) => {
                // Without a battery the level says nothing.
                let is_there = condition.is_none_or(|condition| !condition.disconnected());
                is_there.then_some(match *level {
                    BATTERY_LOW => Value::BatteryLow,
                    level => Value::BatteryPercent(level),
                })
            }
            _ => None,
        }
    }
}

fn now<T: Copy>(report: &Report<T>) -> Option<T> {
    report.current.and_then(State::known)
}

/// The level of an order: "on" is all of it.
const fn ordered(level: u8) -> Option<Value> {
    match level {
        0..=99 => Some(Value::Level(level)),
        SWITCH_ON => Some(Value::Level(99)),
        _ => None,
    }
}

/// The colour of an order for one part, or of a report. An order for more than
/// one is no single value.
fn component(command: &ColorSwitch) -> Option<Value> {
    let (component, intensity) = match command {
        ColorSwitch::Report {
            component, current, ..
        } => (*component, *current),
        ColorSwitch::Set { components, .. } => match components.as_slice() {
            [(component, strength)] => (*component, *strength),
            _ => return None,
        },
        _ => return None,
    };
    Some(Value::ColorComponent {
        component,
        intensity,
    })
}

fn temperature(number: FixedPoint) -> Value {
    Value::Temperature {
        value: number.value(),
        unit: match number.scale() {
            1 => TemperatureUnit::Fahrenheit,
            _ => TemperatureUnit::Celsius,
        },
    }
}

/// What a sensor measures. The kind alone does not say it: brightness comes in
/// lux and in percent, power in watts and in BTU an hour.
fn measured(sensor_type: u8, number: FixedPoint) -> Value {
    let quantity = match (sensor_type, number.scale()) {
        (0x01, 0 | 1) => return temperature(number),
        (0x05, 0) => return Value::Humidity(number.value()),
        (0x03, 1) => Quantity::Luminance,
        (0x04, 0) => Quantity::Power,
        _ => Quantity::Generic,
    };
    Value::Measurement {
        value: number.value(),
        quantity,
    }
}

/// What a meter measures: only electricity has kilowatt-hours and watts here.
fn metered(reading: &MeterReading) -> Value {
    Value::Measurement {
        value: reading.value.value(),
        quantity: match (reading.meter_type, reading.scale) {
            (1, 0) => Quantity::Energy,
            (1, 2) => Quantity::Power,
            _ => Quantity::Generic,
        },
    }
}
