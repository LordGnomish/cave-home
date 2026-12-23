// SPDX-License-Identifier: Apache-2.0
//! The services for what the services of the home do not take yet: colors,
//! effects, transitions, and the choice of a preset or a playlist.
//!
//! They take what `light.turn_on`, `light.turn_off` and `select.select_option`
//! of Home Assistant take (`components/{light,select}/__init__.py`, release
//! 2026.5.2), and `palette`, `speed` and `intensity`. For the rest they behave
//! as those of the home: an entity that is not there is left out and named in
//! the log, something a service does not take is an error before anybody is
//! asked, and all strips are asked at the same time.

use super::entities::PLATFORM;
use super::orders::{Color, Wanted, Wish};
use super::{LOG, Places};
use crate::message::whole;
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_automation::state::valid_entity_id;
use cave_home_hub::{HassError, ServiceRegistry};
use futures::future::join_all;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::fmt;
use std::num::NonZeroU8;
use std::sync::Arc;

const TURN_ON: &str = "turn_on";
const TURN_OFF: &str = "turn_off";
const SELECT_OPTION: &str = "select_option";
const ALL: [&str; 3] = [TURN_ON, TURN_OFF, SELECT_OPTION];

const ENTITY_ID: &str = "entity_id";
const COLORS: [&str; 3] = ["rgb_color", "rgbw_color", "color_temp_kelvin"];

/// The longest transition, in seconds
/// (<https://kno.wled.ge/interfaces/json-api/#state-object>).
const LONGEST_TRANSITION: f64 = 65.0;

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
    /// Have them in `registry`, for the entities in `places`.
    pub fn register(registry: Arc<ServiceRegistry>, places: &Arc<Places>) -> Self {
        for service in ALL {
            let places = places.clone();
            registry.register(
                PLATFORM,
                service,
                service_handler(move |call| {
                    let places = places.clone();
                    async move {
                        let (ids, wish) = read(service, &call.data)?;
                        ask(&places, service, ids, wish).await.map(|()| None)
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

/// Ask everything in `ids` for `wish`.
async fn ask(
    places: &Places,
    service: &str,
    ids: BTreeSet<String>,
    wish: Wish,
) -> Result<(), HassError> {
    let (mut ways, mut missing) = (Vec::new(), Vec::new());
    for id in ids {
        match places.way(&id) {
            Some(way) => ways.push((id, way)),
            None => missing.push(id),
        }
    }
    if !missing.is_empty() {
        tracing::warn!(
            target: LOG,
            "{PLATFORM}.{service}: {} missing or not available",
            missing.join(", ")
        );
    }
    let answers = join_all(ways.into_iter().map(|(id, way)| {
        let wish = wish.clone();
        async move { way.ask(wish).await.map_err(|why| format!("{id}: {why}")) }
    }))
    .await;
    let failed: Vec<String> = answers.into_iter().filter_map(Result::err).collect();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(HassError::Other(failed.join("; ")))
    }
}

/// Whom a call is for, and what it wants.
fn read(service: &str, data: &Value) -> Result<(BTreeSet<String>, Wish), HassError> {
    let read = || {
        let none = Map::new();
        let fields = match data {
            Value::Null => &none,
            Value::Object(fields) => fields,
            _ => return Err("takes names with values".to_owned()),
        };
        let known: &[&str] = match service {
            TURN_ON => &[
                "brightness",
                "brightness_pct",
                "rgb_color",
                "rgbw_color",
                "color_temp_kelvin",
                "effect",
                "palette",
                "speed",
                "intensity",
                "transition",
            ],
            TURN_OFF => &["transition"],
            _ => &["option"],
        };
        let mut names = fields.keys().map(String::as_str);
        if let Some(name) = names.find(|name| *name != ENTITY_ID && !known.contains(name)) {
            return Err(format!("does not take `{name}`"));
        }
        let ids = entity_ids(fields.get(ENTITY_ID))?;
        let wish = if service == SELECT_OPTION {
            let option = text(fields, "option")?;
            Wish::Choose(option.ok_or_else(|| "needs an `option`".to_owned())?)
        } else {
            Wish::Light(wanted(service == TURN_ON, fields)?)
        };
        Ok((ids, wish))
    };
    read().map_err(|why| HassError::ServiceValidationError(format!("{PLATFORM}.{service} {why}")))
}

fn entity_ids(given: Option<&Value>) -> Result<BTreeSet<String>, String> {
    let given = given.ok_or_else(|| format!("needs an `{ENTITY_ID}`"))?;
    let wrong = |id: &Value| format!("cannot be for {id}, which is no entity id");
    let named: Vec<&str> = match given {
        Value::String(text) => text.split(',').collect(),
        Value::Array(list) => list
            .iter()
            .map(|id| id.as_str().ok_or_else(|| wrong(id)))
            .collect::<Result<_, _>>()?,
        other => return Err(wrong(other)),
    };
    let ids = named.into_iter().map(|id| {
        let id = id.trim().to_lowercase();
        if valid_entity_id(&id) {
            Ok(id)
        } else {
            Err(wrong(&Value::String(id)))
        }
    });
    ids.collect()
}

fn wanted(on: bool, fields: &Map<String, Value>) -> Result<Wanted, String> {
    let given = COLORS.iter().filter(|name| fields.contains_key(**name));
    if given.count() > 1 {
        return Err(format!("takes only one of `{}`", COLORS.join("`, `")));
    }
    let color = if let Some(color) = fields.get(COLORS[0]) {
        Some(Color::Rgb(bytes(COLORS[0], color)?))
    } else if let Some(color) = fields.get(COLORS[1]) {
        Some(Color::Rgbw(bytes(COLORS[1], color)?))
    } else {
        within(fields, COLORS[2], f64::from(u16::MAX))?.map(|kelvin| Color::White(whole(kelvin)))
    };
    let of_255 = |name| {
        let value = within(fields, name, 255.0)?;
        Ok::<_, String>(value.map(byte))
    };
    let brightness = match (
        of_255("brightness")?,
        within(fields, "brightness_pct", 100.0)?,
    ) {
        (Some(_), Some(_)) => {
            return Err("takes either `brightness` or `brightness_pct`".to_owned());
        }
        // As Python rounds: from the middle to the even neighbour.
        (None, Some(part)) => Some(byte((255.0 * part / 100.0).round_ties_even())),
        (brightness, None) => brightness,
    };
    let transition = within(fields, "transition", LONGEST_TRANSITION)?;
    let transition = transition.map(|seconds| whole((seconds * 10.0).round()));
    if brightness == Some(0) {
        // On with no light at all is off, as in the home.
        return Ok(Wanted {
            transition,
            ..Wanted::default()
        });
    }
    Ok(Wanted {
        on,
        brightness: brightness.and_then(NonZeroU8::new),
        color,
        effect: text(fields, "effect")?,
        palette: text(fields, "palette")?,
        speed: of_255("speed")?,
        intensity: of_255("intensity")?,
        transition,
    })
}

fn text(fields: &Map<String, Value>, name: &str) -> Result<Option<String>, String> {
    match fields.get(name) {
        None => Ok(None),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.clone())),
        Some(_) => Err(format!("takes a name for `{name}`")),
    }
}

/// The number called `name`, from 0 to `most`.
fn within(fields: &Map<String, Value>, name: &str, most: f64) -> Result<Option<f64>, String> {
    let Some(value) = fields.get(name) else {
        return Ok(None);
    };
    let number = number(value).filter(|number| (0.0..=most).contains(number));
    number
        .map(Some)
        .ok_or_else(|| format!("takes 0 to {most} for `{name}`"))
}

/// The number that `value` is, or that is written in it: a file may have it in
/// quotes.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::String(text) => text.trim().parse().ok(),
        value => value.as_f64(),
    }
}

fn bytes<const N: usize>(name: &str, value: &Value) -> Result<[u8; N], String> {
    let read = || {
        let parts: Vec<u8> = value
            .as_array()?
            .iter()
            .map(|part| {
                number(part)
                    .filter(|part| (0.0..=255.0).contains(part))
                    .map(byte)
            })
            .collect::<Option<_>>()?;
        parts.try_into().ok()
    };
    read().ok_or_else(|| format!("takes a list of {N} numbers from 0 to 255 for `{name}`"))
}

fn byte(value: f64) -> u8 {
    u8::try_from(whole(value)).unwrap_or(u8::MAX)
}
