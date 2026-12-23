// SPDX-License-Identifier: Apache-2.0
//! The services for what the hub has none for: covers, locks, heating, fans,
//! buttons, numbers and selections.
//!
//! The hub asks lights and switches itself. For the rest an entity can only
//! report, so this adapter registers what is missing, for its own entities.
//! It leaves alone what somebody else has registered before, and takes its own
//! away when it stops.
//!
//! The services, their fields and their values are those of Home Assistant
//! 2026.5.2 (Apache-2.0, `components/*/__init__.py`), and `entity_id` is what
//! it is for the services of the hub: one id, several with commas between
//! them, a list, `all` or `none`. Something a service does not take is an
//! error, and nobody has been asked then.

use super::TARGET;
use super::line::{Directory, Refusal};
use super::wish::{ClimateWish, CoverWish, FanWish, LockWish, SelectWish, Wish};
use cave_home_automation::service::{ServiceResponse, service_handler};
use cave_home_automation::state::valid_entity_id;
use cave_home_automation::{HassError, HassResult, ServiceCall, SupportsResponse};
use cave_home_hub::Home;
use futures::future::join_all;
use serde_json::{Map, Value, json};
use std::sync::Arc;

const ENTITY_ID: &str = "entity_id";

type Fields = Map<String, Value>;

/// A service: its domain, its name, the fields it takes besides `entity_id`,
/// and what they are together.
type Service = (
    &'static str,
    &'static str,
    &'static [&'static str],
    fn(&Fields) -> Result<Wish, String>,
);

const TEMPERATURES: &[&str] = &[
    "temperature",
    "target_temp_high",
    "target_temp_low",
    "hvac_mode",
];

const SERVICES: &[Service] = &[
    ("cover", "open_cover", &[], |_| {
        Ok(Wish::Cover(CoverWish::Open))
    }),
    ("cover", "close_cover", &[], |_| {
        Ok(Wish::Cover(CoverWish::Close))
    }),
    ("cover", "stop_cover", &[], |_| {
        Ok(Wish::Cover(CoverWish::Stop))
    }),
    ("cover", "toggle", &[], |_| {
        Ok(Wish::Cover(CoverWish::Toggle))
    }),
    ("cover", "set_cover_position", &["position"], |fields| {
        needed("position", percentage(fields, "position")?)
            .map(|to| Wish::Cover(CoverWish::Position(to)))
    }),
    ("cover", "open_cover_tilt", &[], |_| {
        Ok(Wish::Cover(CoverWish::OpenTilt))
    }),
    ("cover", "close_cover_tilt", &[], |_| {
        Ok(Wish::Cover(CoverWish::CloseTilt))
    }),
    ("cover", "stop_cover_tilt", &[], |_| {
        Ok(Wish::Cover(CoverWish::StopTilt))
    }),
    ("cover", "toggle_cover_tilt", &[], |_| {
        Ok(Wish::Cover(CoverWish::ToggleTilt))
    }),
    (
        "cover",
        "set_cover_tilt_position",
        &["tilt_position"],
        |fields| {
            needed("tilt_position", percentage(fields, "tilt_position")?)
                .map(|to| Wish::Cover(CoverWish::TiltPosition(to)))
        },
    ),
    ("lock", "lock", &["code"], |fields| {
        Ok(Wish::Lock(LockWish::Lock, text(fields, "code")?))
    }),
    ("lock", "unlock", &["code"], |fields| {
        Ok(Wish::Lock(LockWish::Unlock, text(fields, "code")?))
    }),
    ("lock", "open", &["code"], |fields| {
        Ok(Wish::Lock(LockWish::Open, text(fields, "code")?))
    }),
    ("climate", "turn_on", &[], |_| {
        Ok(Wish::TurnOn { brightness: None })
    }),
    ("climate", "turn_off", &[], |_| Ok(Wish::TurnOff)),
    ("climate", "toggle", &[], |_| Ok(Wish::Toggle)),
    ("climate", "set_hvac_mode", &["hvac_mode"], |fields| {
        needed("hvac_mode", text(fields, "hvac_mode")?)
            .map(|to| Wish::Climate(ClimateWish::Mode(to)))
    }),
    ("climate", "set_temperature", TEMPERATURES, temperature),
    ("climate", "set_humidity", &["humidity"], |fields| {
        let humidity = needed("humidity", number(fields, "humidity")?)?;
        Ok(Wish::Climate(ClimateWish::Humidity(humidity as i32)))
    }),
    ("climate", "set_fan_mode", &["fan_mode"], |fields| {
        needed("fan_mode", text(fields, "fan_mode")?).map(|to| Wish::Climate(ClimateWish::Fan(to)))
    }),
    ("climate", "set_preset_mode", &["preset_mode"], |fields| {
        needed("preset_mode", text(fields, "preset_mode")?)
            .map(|to| Wish::Climate(ClimateWish::Preset(to)))
    }),
    ("climate", "set_swing_mode", &["swing_mode"], |fields| {
        needed("swing_mode", text(fields, "swing_mode")?)
            .map(|to| Wish::Climate(ClimateWish::Swing(to)))
    }),
    ("fan", "turn_on", &["percentage", "preset_mode"], |fields| {
        Ok(Wish::Fan(FanWish::TurnOn {
            percentage: percentage(fields, "percentage")?,
            preset: text(fields, "preset_mode")?,
        }))
    }),
    ("fan", "turn_off", &[], |_| Ok(Wish::TurnOff)),
    ("fan", "toggle", &[], |_| Ok(Wish::Toggle)),
    ("fan", "set_percentage", &["percentage"], |fields| {
        needed("percentage", percentage(fields, "percentage")?)
            .map(|to| Wish::Fan(FanWish::Percentage(to)))
    }),
    ("fan", "increase_speed", &["percentage_step"], |fields| {
        Ok(Wish::Fan(FanWish::Faster(percentage(
            fields,
            "percentage_step",
        )?)))
    }),
    ("fan", "decrease_speed", &["percentage_step"], |fields| {
        Ok(Wish::Fan(FanWish::Slower(percentage(
            fields,
            "percentage_step",
        )?)))
    }),
    ("fan", "oscillate", &["oscillating"], |fields| {
        needed("oscillating", truth(fields, "oscillating")?)
            .map(|to| Wish::Fan(FanWish::Oscillate(to)))
    }),
    ("fan", "set_direction", &["direction"], |fields| {
        needed("direction", text(fields, "direction")?).map(|to| Wish::Fan(FanWish::Direction(to)))
    }),
    ("fan", "set_preset_mode", &["preset_mode"], |fields| {
        needed("preset_mode", text(fields, "preset_mode")?).map(|to| Wish::Fan(FanWish::Preset(to)))
    }),
    ("button", "press", &[], |_| Ok(Wish::Press)),
    ("number", "set_value", &["value"], |fields| {
        needed("value", number(fields, "value")?).map(Wish::SetValue)
    }),
    ("select", "select_option", &["option"], |fields| {
        needed("option", text(fields, "option")?).map(|to| Wish::Select(SelectWish::Option(to)))
    }),
    ("select", "select_first", &[], |_| {
        Ok(Wish::Select(SelectWish::First))
    }),
    ("select", "select_last", &[], |_| {
        Ok(Wish::Select(SelectWish::Last))
    }),
    ("select", "select_next", &["cycle"], |fields| {
        Ok(Wish::Select(SelectWish::Next(
            truth(fields, "cycle")?.unwrap_or(true),
        )))
    }),
    ("select", "select_previous", &["cycle"], |fields| {
        Ok(Wish::Select(SelectWish::Previous(
            truth(fields, "cycle")?.unwrap_or(true),
        )))
    }),
];

/// The services this adapter has registered. They are taken away when this is
/// dropped.
pub struct Registered {
    home: Home,
    names: Vec<(&'static str, &'static str)>,
}

impl Registered {
    /// Register what `home` does not have yet, for the entities in
    /// `directory`.
    pub fn new(home: Home, directory: &Arc<Directory>) -> Self {
        let services = home.services();
        let mut names = Vec::new();
        for (domain, name, fields, wish) in SERVICES {
            if services.has_service(domain, name) {
                continue;
            }
            let directory = directory.clone();
            services.register(
                domain,
                name,
                service_handler(move |call| ask(directory.clone(), call, *wish)),
                Some(Arc::new(move |data| {
                    checked(data, fields, *wish).map_err(|why| {
                        HassError::ServiceValidationError(format!("{domain}.{name} {why}"))
                    })
                })),
                SupportsResponse::None,
            );
            names.push((*domain, *name));
        }
        Self { home, names }
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        for (domain, name) in &self.names {
            self.home.services().remove(domain, name);
        }
    }
}

/// The `data` of a call with a list of ids, or `all`, in it.
fn checked(
    data: &Value,
    known: &[&str],
    wish: fn(&Fields) -> Result<Wish, String>,
) -> Result<Value, String> {
    let mut fields = match data {
        Value::Null => Fields::new(),
        Value::Object(fields) => fields.clone(),
        _ => return Err("takes names with values".to_owned()),
    };
    let is_known = |name: &&String| *name == ENTITY_ID || known.contains(&name.as_str());
    if let Some(name) = fields.keys().find(|name| !is_known(name)) {
        return Err(format!("does not take `{name}`"));
    }
    wish(&fields)?;
    let given = fields
        .get(ENTITY_ID)
        .ok_or_else(|| format!("needs an `{ENTITY_ID}`"))?;
    let ids = match given.as_str().map(str::to_lowercase).as_deref() {
        Some("all") => json!("all"),
        Some("none") => json!([]),
        _ => json!(entity_ids(given)?),
    };
    fields.insert(ENTITY_ID.to_owned(), ids);
    Ok(Value::Object(fields))
}

/// The entity ids in `given`, each of them once.
fn entity_ids(given: &Value) -> Result<Vec<String>, String> {
    let none = |value: &Value| format!("cannot be for {value}, which is no entity id");
    let named: Vec<&str> = match given {
        Value::String(text) => text.split(',').map(str::trim).collect(),
        Value::Array(list) => list
            .iter()
            .map(|id| id.as_str().ok_or_else(|| none(id)))
            .collect::<Result<_, _>>()?,
        other => return Err(none(other)),
    };
    let mut ids = Vec::new();
    for id in named {
        let id = id.to_lowercase();
        if !valid_entity_id(&id) {
            return Err(none(&json!(id)));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

fn needed<T>(name: &str, value: Option<T>) -> Result<T, String> {
    value.ok_or_else(|| format!("needs a `{name}`"))
}

fn text(fields: &Fields, name: &str) -> Result<Option<String>, String> {
    match fields.get(name) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(Value::Number(number)) => Ok(Some(number.to_string())),
        Some(_) => Err(format!("takes a text for `{name}`")),
    }
}

/// A number, or text with one in it: a file may have it in quotes.
fn number(fields: &Fields, name: &str) -> Result<Option<f64>, String> {
    let Some(value) = fields.get(name) else {
        return Ok(None);
    };
    let number = match value {
        Value::String(text) => text.trim().parse().ok(),
        value => value.as_f64(),
    };
    let number = number.filter(|number| number.is_finite());
    number
        .map(Some)
        .ok_or_else(|| format!("takes a number for `{name}`"))
}

/// A whole number from 0 to 100. What is behind a point does not count.
fn percentage(fields: &Fields, name: &str) -> Result<Option<u8>, String> {
    let Some(number) = number(fields, name)? else {
        return Ok(None);
    };
    let whole = u8::try_from(number.trunc() as i32).ok();
    whole
        .filter(|whole| *whole <= 100)
        .map(Some)
        .ok_or_else(|| format!("takes 0 to 100 for `{name}`"))
}

/// Yes or no, in the words that Home Assistant takes for them.
fn truth(fields: &Fields, name: &str) -> Result<Option<bool>, String> {
    let truth = match fields.get(name) {
        None => return Ok(None),
        Some(Value::Bool(truth)) => Some(*truth),
        Some(Value::Number(number)) => number.as_f64().map(|number| number != 0.0),
        Some(Value::String(text)) => match &*text.trim().to_lowercase() {
            "1" | "true" | "yes" | "on" | "enable" => Some(true),
            "0" | "false" | "no" | "off" | "disable" => Some(false),
            _ => None,
        },
        Some(_) => None,
    };
    truth
        .map(Some)
        .ok_or_else(|| format!("takes true or false for `{name}`"))
}

fn temperature(fields: &Fields) -> Result<Wish, String> {
    let (target, low, high) = (
        number(fields, "temperature")?,
        number(fields, "target_temp_low")?,
        number(fields, "target_temp_high")?,
    );
    if target.is_none() && (low.is_none() || high.is_none()) {
        return Err(if low.is_none() && high.is_none() {
            "needs a `temperature`".to_owned()
        } else {
            "needs both `target_temp_low` and `target_temp_high`".to_owned()
        });
    }
    let mode = text(fields, "hvac_mode")?;
    Ok(Wish::Climate(ClimateWish::Temperature {
        mode,
        target,
        low,
        high,
    }))
}

/// Carry out a call: ask all devices at the same time. If one of them could
/// not be asked, the others have been all the same, and the call returns the
/// error.
async fn ask(
    directory: Arc<Directory>,
    call: ServiceCall,
    wish: fn(&Fields) -> Result<Wish, String>,
) -> HassResult<ServiceResponse> {
    let fields = call.data.as_object().cloned().unwrap_or_default();
    let wish = wish(&fields).map_err(HassError::ServiceValidationError)?;
    let of_domain = directory.of(&call.domain);
    let named = call.data[ENTITY_ID].as_array().map(|ids| {
        let ids = ids.iter().filter_map(Value::as_str);
        ids.map(str::to_owned).collect::<Vec<_>>()
    });
    let is_for_all = named.is_none();
    let mut missing = Vec::new();
    let mut ways = Vec::new();
    for id in named.unwrap_or_else(|| of_domain.clone()) {
        let way = directory.get(&id).filter(|_| of_domain.contains(&id));
        match way.filter(|way| way.line.is_available()) {
            Some(way) => ways.push((id, way)),
            None => missing.push(id),
        }
    }
    if !missing.is_empty() && !is_for_all {
        tracing::warn!(
            target: TARGET,
            "{}.{}: {} missing or not available",
            call.domain,
            call.service,
            missing.join(", ")
        );
    }
    let answers = join_all(ways.into_iter().map(|(id, way)| {
        let wish = wish.clone();
        async move { (id, way.ask(wish).await) }
    }))
    .await;
    let failed: Vec<String> = answers
        .into_iter()
        .filter_map(|(id, answer)| match answer {
            // What a whole house is asked for is for those who can.
            Err(Refusal::NotSupported) if is_for_all => None,
            Err(refusal) => Some(format!("{id}: {refusal}")),
            Ok(()) => None,
        })
        .collect();
    if failed.is_empty() {
        Ok(None)
    } else {
        Err(HassError::Other(failed.join("; ")))
    }
}
