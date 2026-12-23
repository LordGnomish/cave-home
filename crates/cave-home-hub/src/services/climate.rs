// SPDX-License-Identifier: Apache-2.0
//! `climate`: heaters, thermostats and air conditioners
//! (`components/climate/__init__.py`).
//!
//! | service | takes |
//! |---|---|
//! | `turn_on`, `turn_off`, `toggle` | |
//! | `set_temperature` | `temperature`, or `target_temp_low` and `target_temp_high`; `hvac_mode` as well |
//! | `set_hvac_mode` | `hvac_mode` |
//! | `set_humidity` | `humidity` |
//! | `set_preset_mode`, `set_fan_mode`, `set_swing_mode`, `set_swing_horizontal_mode` | `preset_mode`, `fan_mode`, `swing_mode`, `swing_horizontal_mode` |
//!
//! What is beyond the limits of a device, and a mode it has not reported, is an
//! error. Temperatures are in °C, those of the devices as well.

use super::fields::{Fields, byte, number, text, whole};
use super::{Ask, Entity, Kind, Service, plain};
use crate::command::{Climate, HvacMode, Percent, Temperature};
use crate::feature::climate::{
    FAN_MODE, PRESET_MODE, SWING_HORIZONTAL_MODE, SWING_MODE, TARGET_HUMIDITY, TARGET_TEMPERATURE,
    TARGET_TEMPERATURE_RANGE, TURN_OFF, TURN_ON,
};
use crate::{Command, ControlError};

const TO: &str = "temperature";
const LOW: &str = "target_temp_low";
const HIGH: &str = "target_temp_high";

pub const CLIMATE: Kind = Kind {
    domain: "climate",
    features: |_| 0,
    services: &[
        plain("turn_on", &[TURN_ON], |_| {
            Ok(Box::new(|device| Ok(on(device))))
        }),
        plain("turn_off", &[TURN_OFF], |_| Ok(Box::new(|_| Ok(OFF)))),
        plain("toggle", &[TURN_OFF, TURN_ON], |_| {
            let toggled = |device: &Entity| if device.is("off") { on(device) } else { OFF };
            Ok(Box::new(move |device| Ok(toggled(device))))
        }),
        Service {
            name: "set_temperature",
            takes: &[&[TO, LOW, HIGH, "hvac_mode"]],
            needs: &[TARGET_TEMPERATURE, TARGET_TEMPERATURE_RANGE],
            read: temperature,
        },
        Service {
            name: "set_hvac_mode",
            takes: &[&["hvac_mode"]],
            needs: &[],
            read: |fields| {
                let mode = mode(fields)?.ok_or("needs a `hvac_mode`")?;
                Ok(Box::new(move |device| {
                    device.one_of("hvac_modes", "hvac_mode", mode.word())?;
                    Ok(Command::Climate(Climate::Mode(mode)))
                }))
            },
        },
        Service {
            name: "set_humidity",
            takes: &[&["humidity"]],
            needs: &[TARGET_HUMIDITY],
            read: |fields| {
                let humidity = whole("humidity", fields.need("humidity")?)?;
                Ok(Box::new(move |device| {
                    let (least, most) = (("min_humidity", 30.0), ("max_humidity", 99.0));
                    let humidity = device.within("humidity", humidity, least, most)?;
                    let humidity = Percent::new(byte(humidity)).ok_or("takes a part of 100")?;
                    Ok(Command::Climate(Climate::Humidity(humidity)))
                }))
            },
        },
        Service {
            name: "set_preset_mode",
            takes: &[&["preset_mode"]],
            needs: &[PRESET_MODE],
            read: |fields| one_of("preset_modes", "preset_mode", fields, Climate::Preset),
        },
        Service {
            name: "set_fan_mode",
            takes: &[&["fan_mode"]],
            needs: &[FAN_MODE],
            read: |fields| one_of("fan_modes", "fan_mode", fields, Climate::FanMode),
        },
        Service {
            name: "set_swing_mode",
            takes: &[&["swing_mode"]],
            needs: &[SWING_MODE],
            read: |fields| one_of("swing_modes", "swing_mode", fields, Climate::SwingMode),
        },
        Service {
            name: "set_swing_horizontal_mode",
            takes: &[&["swing_horizontal_mode"]],
            needs: &[SWING_HORIZONTAL_MODE],
            read: |fields| {
                let (list, name) = ("swing_horizontal_modes", "swing_horizontal_mode");
                one_of(list, name, fields, Climate::SwingHorizontalMode)
            },
        },
    ],
};

const OFF: Command = Command::Climate(Climate::Off);

/// `ClimateEntity.async_turn_on`: into the only mode besides off, or into the
/// first of three.
fn on(device: &Entity) -> Command {
    let modes = device.words("hvac_modes");
    let modes: Vec<HvacMode> = modes.into_iter().filter_map(HvacMode::from_word).collect();
    let mode = match modes.as_slice() {
        [HvacMode::Off, mode] | [mode, HvacMode::Off] => Some(*mode),
        modes => [HvacMode::HeatCool, HvacMode::Heat, HvacMode::Cool]
            .into_iter()
            .find(|mode| modes.contains(mode)),
    };
    Command::Climate(Climate::On(mode))
}

/// The mode in the field `name`, one of those in the attribute `list`.
fn one_of(
    list: &'static str,
    name: &'static str,
    fields: Fields<'_>,
    command: fn(String) -> Climate,
) -> Result<Ask, String> {
    let mode = text(name, fields.need(name)?)?;
    Ok(Box::new(move |device| {
        let mode = device.one_of(list, name, &mode)?;
        Ok(Command::Climate(command(mode)))
    }))
}

fn mode(fields: Fields<'_>) -> Result<Option<HvacMode>, String> {
    let Some(value) = fields.get("hvac_mode") else {
        return Ok(None);
    };
    let known = value.as_str().and_then(HvacMode::from_word);
    known.map(Some).ok_or_else(|| {
        let words = HvacMode::ALL.map(HvacMode::word).join("`, `");
        format!("takes `{words}` for `hvac_mode`")
    })
}

/// `SET_TEMPERATURE_SCHEMA` and `async_service_temperature_set`.
fn temperature(fields: Fields<'_>) -> Result<Ask, String> {
    let degrees = |name| fields.get(name).map(|value| number(name, value));
    let (to, low, high) = (degrees(TO), degrees(LOW), degrees(HIGH));
    let to = match (to.transpose()?, low.transpose()?, high.transpose()?) {
        (Some(to), None, None) => Temperature::To(to),
        (None, Some(low), Some(high)) if low > high => {
            return Err(format!("takes no `{LOW}` that is higher than `{HIGH}`"));
        }
        (None, Some(low), Some(high)) => Temperature::Between(low, high),
        (None, None, None) => return Err(format!("needs a `{TO}`")),
        (None, _, None) => return Err(format!("needs a `{HIGH}`")),
        (None, None, _) => return Err(format!("needs a `{LOW}`")),
        (Some(_), _, _) => return Err(format!("takes either `{TO}` or `{LOW}` and `{HIGH}`")),
    };
    let mode = mode(fields)?;
    Ok(Box::new(move |device| {
        let within = |name, value| {
            let (least, most) = (("min_temp", 7.0), ("max_temp", 35.0));
            device.within(name, value, least, most)
        };
        let needs = match to {
            Temperature::To(to) => {
                within(TO, to)?;
                TARGET_TEMPERATURE
            }
            Temperature::Between(low, high) => {
                within(LOW, low)?;
                within(HIGH, high)?;
                TARGET_TEMPERATURE_RANGE
            }
        };
        if !device.can(needs) {
            return Err(ControlError::NotSupported.to_string());
        }
        Ok(Command::Climate(Climate::Temperature { to, mode }))
    }))
}
