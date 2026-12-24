// SPDX-License-Identifier: Apache-2.0
//! `humidifier`: `turn_on`, `turn_off`, `toggle`, `set_humidity` with a
//! `humidity` from `min_humidity` to `max_humidity`, which are 0 and 100 for one
//! that does not say, and `set_mode` with a `mode`
//! (`components/humidifier/services.py`).

use super::{Kind, Service, always, plain};
use crate::Command;
use crate::command::Humidifier;
use crate::feature::humidifier::MODES;

pub const HUMIDIFIER: Kind = Kind {
    domain: "humidifier",
    features: |_| 0,
    services: &[
        plain("turn_on", &[], |_| {
            Ok(always(Command::Humidifier(Humidifier::On)))
        }),
        plain("turn_off", &[], |_| {
            Ok(always(Command::Humidifier(Humidifier::Off)))
        }),
        plain("toggle", &[], |_| {
            Ok(Box::new(|device| {
                Ok(Command::Humidifier(if device.is("on") {
                    Humidifier::Off
                } else {
                    Humidifier::On
                }))
            }))
        }),
        Service {
            name: "set_humidity",
            takes: &[&["humidity"]],
            needs: &[],
            read: |fields| {
                let humidity = fields.need("humidity")?.percent()?;
                Ok(Box::new(move |device| {
                    let (least, most) = (("min_humidity", 0.0), ("max_humidity", 100.0));
                    device.within("humidity", humidity.get().into(), least, most)?;
                    Ok(Command::Humidifier(Humidifier::Humidity(humidity)))
                }))
            },
        },
        Service {
            name: "set_mode",
            takes: &[&["mode"]],
            needs: &[MODES],
            read: |fields| {
                let mode = fields.need("mode")?.text()?;
                Ok(always(Command::Humidifier(Humidifier::Mode(mode))))
            },
        },
    ],
};
