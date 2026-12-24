// SPDX-License-Identifier: Apache-2.0
//! What is measured: numbers and texts (`components/esphome/sensor.py`,
//! `components/sensor/__init__.py`).

use super::numbers::{finite, text as number_text};
use super::set;
use crate::messages::{
    ListEntitiesSensorResponse, ListEntitiesTextSensorResponse, SensorStateResponse,
    TextSensorStateResponse,
};
use cave_home_hub::Attributes;
use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use serde_json::json;

const TIMESTAMP: &str = "timestamp";
/// When the device was started.
const UPTIME: &str = "uptime";
const DATE: &str = "date";

const MEASUREMENT: i32 = 1;
/// `LAST_RESET_AUTO`: how a device once said that something only grows.
const GROWS: i32 = 2;

pub fn sensor(
    listed: &ListEntitiesSensorResponse,
    state: Option<&SensorStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    let class = match listed.state_class {
        MEASUREMENT if listed.legacy_last_reset_type == GROWS => Some("total_increasing"),
        MEASUREMENT => Some("measurement"),
        2 => Some("total_increasing"),
        3 => Some("total"),
        4 => Some("measurement_angle"),
        _ => None,
    };
    if let Some(class) = class {
        set(attributes, "state_class", json!(class));
    }
    let value = finite(state.filter(|is| !is.missing_state)?.state)?;
    if [TIMESTAMP, UPTIME].contains(&&*listed.device_class) {
        // The seconds since 1970, far below the largest there are.
        return DateTime::from_timestamp(value as i64, 0).map(moment);
    }
    Some(number_text(value))
}

pub fn text(
    listed: &ListEntitiesTextSensorResponse,
    state: Option<&TextSensorStateResponse>,
) -> Option<String> {
    let text = &state.filter(|is| !is.missing_state)?.state;
    match &*listed.device_class {
        TIMESTAMP => {
            let time = DateTime::parse_from_rfc3339(text.trim()).ok()?;
            Some(moment(time.with_timezone(&Utc)))
        }
        DATE => {
            let day = text.trim().get(..10)?;
            let day = day.parse::<NaiveDate>().ok()?;
            Some(day.to_string())
        }
        _ => Some(text.clone()),
    }
}

fn moment(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, false)
}
