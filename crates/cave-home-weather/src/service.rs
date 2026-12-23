// SPDX-License-Identifier: Apache-2.0
//! The service `weather.get_forecasts`.
//!
//! # Upstream: `homeassistant/components/weather/__init__.py`
//!   (`SERVICE_GET_FORECASTS_SCHEMA`, `async_get_forecasts_service`), release
//!   2026.5.2

use crate::forecast::Forecast;
use crate::weather::{DOMAIN, PLATFORM};
use cave_home_hub::service::{EntityService, Fields, Whom};
use cave_home_hub::{Clock, ControlError, SupportsResponse};
use serde_json::{Value, json};

/// What somebody wants to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Daily,
    Hourly,
    /// Day and night apart, which this source does not say.
    TwiceDaily,
}

pub fn get_forecasts() -> EntityService<Kind> {
    let whom = Whom::Platform {
        platform: PLATFORM,
        domain: DOMAIN,
    };
    EntityService::new(DOMAIN, "get_forecasts", whom, read)
        .takes(&["type"])
        .answers(SupportsResponse::Only)
}

fn read(fields: Fields<'_>) -> Result<Kind, String> {
    let kind = fields.need("type")?;
    match kind.value().as_str() {
        Some("daily") => Ok(Kind::Daily),
        Some("hourly") => Ok(Kind::Hourly),
        Some("twice_daily") => Ok(Kind::TwiceDaily),
        _ => Err(kind.takes("`daily` or `hourly`")),
    }
}

/// What `forecast` says from now on.
pub fn answer(forecast: &Forecast, clock: &Clock, kind: Kind) -> Result<Value, ControlError> {
    let second = clock.now().unix_timestamp();
    let forecast = match kind {
        Kind::Daily => forecast.daily(clock, second),
        Kind::Hourly => forecast.hourly(second),
        Kind::TwiceDaily => {
            let why = "it has a forecast for whole days (`daily`) and one for hours (`hourly`)";
            return Err(ControlError::Unsuitable(why.to_owned()));
        }
    };
    Ok(json!({ "forecast": forecast }))
}
