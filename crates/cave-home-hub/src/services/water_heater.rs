// SPDX-License-Identifier: Apache-2.0
//! `water_heater` (`components/water_heater/services.py`): `turn_on`,
//! `turn_off`, `set_temperature` with a `temperature` and an `operation_mode`,
//! `set_operation_mode`, and `set_away_mode` with an `away_mode` that is `true`
//! or `false`.
//!
//! Home Assistant does not look at the limits of a temperature here. This home
//! does: water that is too hot burns somebody. For a device that has not said how
//! hot it can be that is [`HOTTEST`].

use super::{Kind, Service, always, plain};
use crate::Command;
use crate::command::WaterHeater;
use crate::feature::water_heater::{AWAY_MODE, ON_OFF, OPERATION_MODE, TARGET_TEMPERATURE};
use crate::service::Field;

/// `DEFAULT_MAX_TEMP`, 140 °F.
const HOTTEST: f64 = 60.0;

pub const WATER_HEATER: Kind = Kind {
    domain: "water_heater",
    features: |_| 0,
    services: &[
        plain("turn_on", &[ON_OFF], |_| {
            Ok(always(Command::WaterHeater(WaterHeater::On)))
        }),
        plain("turn_off", &[ON_OFF], |_| {
            Ok(always(Command::WaterHeater(WaterHeater::Off)))
        }),
        Service {
            name: "set_temperature",
            takes: &[&["temperature", "operation_mode"]],
            needs: &[TARGET_TEMPERATURE],
            read: |fields| {
                let to = fields.need("temperature")?.number()?;
                let mode = fields.get("operation_mode").map(Field::text);
                let mode = mode.transpose()?;
                Ok(Box::new(move |device| {
                    let (least, most) = (("min_temp", 0.0), ("max_temp", HOTTEST));
                    device.within("temperature", to, least, most)?;
                    let mode = mode.clone();
                    Ok(Command::WaterHeater(WaterHeater::Temperature { to, mode }))
                }))
            },
        },
        Service {
            name: "set_operation_mode",
            takes: &[&["operation_mode"]],
            needs: &[OPERATION_MODE],
            read: |fields| {
                let mode = fields.need("operation_mode")?.text()?;
                Ok(Box::new(move |device| {
                    let mode = device.one_of("operation_list", "operation_mode", &mode)?;
                    Ok(Command::WaterHeater(WaterHeater::Mode(mode)))
                }))
            },
        },
        Service {
            name: "set_away_mode",
            takes: &[&["away_mode"]],
            needs: &[AWAY_MODE],
            read: |fields| {
                let is_away = fields.need("away_mode")?.yes_or_no()?;
                Ok(always(Command::WaterHeater(WaterHeater::Away(is_away))))
            },
        },
    ],
};
