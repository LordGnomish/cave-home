// SPDX-License-Identifier: Apache-2.0
//! The services for what the services of the home do not take yet: colours,
//! blinds, locks and thermostats.
//!
//! They take what the services of the same names of Home Assistant take
//! (`components/{light,cover,lock,climate}/__init__.py`, release 2026.5.2), as
//! far as a Matter device understands it. Something a service does not take is
//! an error, and nobody has been asked then.

use super::things::PLATFORM;
use super::wish::{Color, Wish};
use super::{Inner, LOG};
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_automation::state::valid_entity_id;
use cave_home_hub::{HassError, ServiceRegistry};
use futures::future::join_all;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::fmt;
use std::num::NonZeroU8;
use std::sync::{Arc, Weak};

const ENTITY_ID: &str = "entity_id";

const ALL: [&str; 12] = [
    "turn_on",
    "turn_off",
    "open_cover",
    "close_cover",
    "stop_cover",
    "set_cover_position",
    "set_cover_tilt_position",
    "lock",
    "unlock",
    "open",
    "set_temperature",
    "set_hvac_mode",
];

/// The services, for as long as this lives.
pub struct Services(Arc<ServiceRegistry>);

impl fmt::Debug for Services {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Services")
    }
}

impl Drop for Services {
    fn drop(&mut self) {
        for service in ALL {
            self.0.remove(PLATFORM, service);
        }
    }
}

impl Services {
    pub fn register(inner: &Arc<Inner>) -> Self {
        let registry = inner.home.services().clone();
        for service in ALL {
            // The home holds its services, and the adapter the home.
            let inner = Arc::downgrade(inner);
            registry.register(
                PLATFORM,
                service,
                service_handler(move |call| {
                    let inner = inner.clone();
                    async move {
                        let (ids, wish) = read(service, &call.data)?;
                        ask(&inner, ids, wish).await.map(|()| None)
                    }
                }),
                Some(Arc::new(move |data| {
                    read(service, data).map(|_| data.clone())
                })),
                SupportsResponse::None,
            );
        }
        Self(registry)
    }
}

/// Ask everything in `ids` for `wish`, all of them at the same time.
async fn ask(inner: &Weak<Inner>, ids: BTreeSet<String>, wish: Wish) -> Result<(), HassError> {
    let stopped = || HassError::Other("your home does not listen to its Matter devices".into());
    let inner = inner.upgrade().ok_or_else(stopped)?;
    let answers = join_all(ids.iter().map(|id| {
        let (inner, wish) = (&inner, wish.clone());
        async move {
            let answer = inner.ask(id, wish).await;
            answer.map_err(|error| format!("{id}: {error}"))
        }
    }))
    .await;
    let failed: Vec<String> = answers.into_iter().filter_map(Result::err).collect();
    if failed.is_empty() {
        return Ok(());
    }
    let failed = failed.join("; ");
    tracing::debug!(target: LOG, "{failed}");
    Err(HassError::Other(failed))
}

/// The data of a call, from which each thing is taken once.
struct Data<'a> {
    service: &'a str,
    rest: Map<String, Value>,
}

impl Data<'_> {
    fn invalid(&self, why: &str) -> HassError {
        let service = self.service;
        HassError::ServiceValidationError(format!("{PLATFORM}.{service} {why}"))
    }

    /// The number called `name`, which is to be from `least` to `most`.
    fn number(&mut self, name: &str, least: f64, most: f64) -> Result<Option<f64>, HassError> {
        let Some(value) = self.rest.remove(name) else {
            return Ok(None);
        };
        let number = value.as_f64().or_else(|| value.as_str()?.parse().ok());
        number
            .filter(|number| (least..=most).contains(number))
            .map(Some)
            .ok_or_else(|| self.invalid(&format!("takes {least} to {most} for `{name}`")))
    }

    /// Two numbers called `name`, each from 0 to its limit.
    fn pair(&mut self, name: &str, most: [f64; 2]) -> Result<Option<(f64, f64)>, HassError> {
        let Some(value) = self.rest.remove(name) else {
            return Ok(None);
        };
        let numbers = value.as_array().map(Vec::as_slice);
        let pair = match numbers {
            Some([first, second]) => first.as_f64().zip(second.as_f64()),
            _ => None,
        };
        let is_good = |(first, second): &(f64, f64)| {
            (0.0..=most[0]).contains(first) && (0.0..=most[1]).contains(second)
        };
        pair.filter(is_good)
            .map(Some)
            .ok_or_else(|| self.invalid(&format!("takes two numbers for `{name}`")))
    }

    fn needed<T>(&self, name: &str, value: Option<T>) -> Result<T, HassError> {
        value.ok_or_else(|| self.invalid(&format!("needs a `{name}`")))
    }

    fn color(&mut self) -> Result<Option<Color>, HassError> {
        let hs = self.pair("hs_color", [360.0, 100.0])?;
        let xy = self.pair("xy_color", [1.0, 1.0])?;
        let white = self.number("color_temp_kelvin", 1.0, 1_000_000.0)?;
        let colors = [
            hs.map(|(hue, saturation)| Color::Hs(hue, saturation)),
            xy.map(|(x, y)| Color::Xy(x, y)),
            white.map(|kelvin| Color::Kelvin(super::wish::rounded(kelvin))),
        ];
        let mut colors = colors.into_iter().flatten();
        let color = colors.next();
        if colors.next().is_some() {
            return Err(self.invalid("takes one colour"));
        }
        Ok(color)
    }

    fn brightness(&mut self) -> Result<Option<f64>, HassError> {
        let of_255 = self.number("brightness", 0.0, 255.0)?;
        let percent = self.number("brightness_pct", 0.0, 100.0)?;
        match (of_255, percent) {
            (Some(_), Some(_)) => Err(self.invalid("takes one brightness")),
            (of_255, percent) => Ok(of_255.or_else(|| percent.map(|part| part * 2.55))),
        }
    }
}

/// Whom a call is for, and what it wants.
fn read(service: &str, data: &Value) -> Result<(BTreeSet<String>, Wish), HassError> {
    let mut data = Data {
        service,
        rest: data.as_object().cloned().unwrap_or_default(),
    };
    let ids = match data.rest.remove(ENTITY_ID) {
        Some(Value::String(ids)) => ids
            .split(',')
            .map(|id| Some(id.trim().to_lowercase()))
            .collect(),
        Some(Value::Array(ids)) => {
            let ids = ids.iter().map(|id| id.as_str().map(str::to_lowercase));
            ids.collect::<Option<BTreeSet<_>>>()
        }
        _ => None,
    };
    let ids = ids.filter(|ids| !ids.is_empty() && ids.iter().all(|id| valid_entity_id(id)));
    let ids = data.needed(ENTITY_ID, ids)?;
    let position = |data: &mut Data<'_>, name| {
        let position = data.number(name, 0.0, 100.0)?;
        data.needed(name, position).map(super::wish::rounded)
    };
    let wish = match service {
        "turn_on" => {
            let color = data.color()?;
            match data.brightness()? {
                // On with no light at all is off.
                Some(brightness) if brightness < 0.5 => Wish::Off,
                brightness => Wish::On {
                    brightness: brightness
                        .and_then(|brightness| NonZeroU8::new(super::wish::rounded(brightness))),
                    color,
                },
            }
        }
        "turn_off" => Wish::Off,
        "open_cover" => Wish::Open,
        "close_cover" => Wish::Close,
        "stop_cover" => Wish::Stop,
        "set_cover_position" => Wish::Position(position(&mut data, "position")?),
        "set_cover_tilt_position" => Wish::Tilt(position(&mut data, "tilt_position")?),
        "lock" => Wish::Lock,
        "unlock" => Wish::Unlock,
        "open" => Wish::OpenDoor,
        "set_temperature" => {
            let degrees = data.number("temperature", -50.0, 100.0)?;
            Wish::Temperature(data.needed("temperature", degrees)?)
        }
        _ => {
            let mode = data.rest.remove("hvac_mode");
            let mode = mode.and_then(|mode| mode.as_str().map(str::to_owned));
            Wish::Mode(data.needed("hvac_mode", mode)?)
        }
    };
    match data.rest.keys().next() {
        Some(name) => Err(data.invalid(&format!("does not take `{name}`"))),
        None => Ok((ids, wish)),
    }
}
