// SPDX-License-Identifier: Apache-2.0
//! The services for what a home has no services of its own for yet: covers,
//! thermostats, locks and buttons.
//!
//! They take what those of Home Assistant take
//! (`components/{cover,climate,lock,button}/__init__.py`, release 2026.5.2),
//! for the things of free@home. For the rest they behave as those of the home:
//! an entity that is not there is left out and named in the log, something a
//! service does not take is an error before anybody is asked, and all things
//! are asked at the same time.

use super::shown::Ways;
use super::things::{HIGHEST, LOWEST};
use super::way::{Way, Wish};
use super::{LOG, time};
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_automation::state::valid_entity_id;
use cave_home_hub::{Attributes, ControlError, HassError, Home, ServiceRegistry};
use futures_util::future::join_all;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const SERVICES: [(&str, &str); 15] = [
    ("cover", "open_cover"),
    ("cover", "close_cover"),
    ("cover", "stop_cover"),
    ("cover", "toggle"),
    ("cover", "set_cover_position"),
    ("cover", "set_cover_tilt_position"),
    ("climate", "turn_on"),
    ("climate", "turn_off"),
    ("climate", "toggle"),
    ("climate", "set_temperature"),
    ("climate", "set_hvac_mode"),
    ("climate", "set_preset_mode"),
    ("lock", "lock"),
    ("lock", "unlock"),
    ("button", "press"),
];

/// The services, for as long as this lives.
pub struct Services {
    registry: Arc<ServiceRegistry>,
    registered: Vec<(&'static str, &'static str)>,
}

impl Drop for Services {
    fn drop(&mut self) {
        for (domain, service) in &self.registered {
            self.registry.remove(domain, service);
        }
    }
}

impl Services {
    /// Have them in `home`, for the things in `ways`. A service that is there
    /// already stays as it is: it is somebody else's.
    pub fn register(home: &Home, ways: &Ways) -> Self {
        let registry = home.services().clone();
        let mut registered = Vec::new();
        for (domain, service) in SERVICES {
            if registry.has_service(domain, service) {
                tracing::warn!(
                    target: LOG,
                    "{domain}.{service} is there already and does nothing for free@home"
                );
                continue;
            }
            let (home, ways) = (home.clone(), ways.clone());
            registry.register(
                domain,
                service,
                service_handler(move |call| {
                    let (home, ways) = (home.clone(), ways.clone());
                    async move {
                        let (whom, asked) = read(domain, service, &call.data)?;
                        ask(&home, &ways, (domain, service), whom, &asked).await?;
                        Ok(None)
                    }
                }),
                Some(Arc::new(move |data| {
                    read(domain, service, data).map(|_| data.clone())
                })),
                SupportsResponse::None,
            );
            registered.push((domain, service));
        }
        Self {
            registry,
            registered,
        }
    }
}

/// Whom a call is for.
enum Whom {
    All,
    These(BTreeSet<String>),
}

/// What a call wants.
enum Asked {
    /// All of these, one after the other.
    Wishes(Vec<Wish>),
    /// The other way round, by the state.
    Toggle,
}

/// Ask everything in `whom` for `asked`.
async fn ask(
    home: &Home,
    ways: &Ways,
    (domain, service): (&str, &str),
    whom: Whom,
    asked: &Asked,
) -> Result<(), HassError> {
    let is_there = |id: &str| {
        id.split_once('.').map(|(of, _)| of) == Some(domain)
            && !home.states().is_state(id, "unavailable")
    };
    let mut things: Vec<(String, Arc<Way>)> = Vec::new();
    let mut missing = Vec::new();
    {
        let ways = ways.lock();
        match whom {
            Whom::All => {
                let ways = ways.iter().filter(|(id, _)| is_there(id));
                things.extend(ways.map(|(id, way)| (id.clone(), way.clone())));
            }
            Whom::These(ids) => {
                for id in ids {
                    match ways.get(&id).filter(|_| is_there(&id)) {
                        Some(way) => things.push((id, way.clone())),
                        None => missing.push(id),
                    }
                }
            }
        }
    }
    if !missing.is_empty() {
        tracing::warn!(
            target: LOG,
            "{domain}.{service}: {} missing or not available",
            missing.join(", ")
        );
    }
    let answers = join_all(things.iter().map(|(id, way)| async move {
        let answer = ask_one(home, id, way, asked).await;
        answer.map_err(|why| format!("{id}: {why}"))
    }))
    .await;
    let failed: Vec<String> = answers.into_iter().filter_map(Result::err).collect();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(HassError::Other(failed.join("; ")))
    }
}

async fn ask_one(home: &Home, id: &str, way: &Way, asked: &Asked) -> Result<(), ControlError> {
    let state = home.states().get(id).map(|state| state.state);
    let state = state.as_deref().unwrap_or_default();
    let toggle;
    let wishes = match asked {
        Asked::Wishes(wishes) => wishes,
        Asked::Toggle => {
            toggle = [other_way_round(home, id, state, way)];
            &toggle[..]
        }
    };
    for wish in wishes {
        // To a blind that stands still it would be one step.
        let moves = ["opening", "closing"].contains(&state) || way.is_about_to_move();
        if *wish == Wish::Stop && !moves {
            continue;
        }
        way.ask(wish).await?;
        if *wish == Wish::Press {
            // A home that has stopped shows nothing any more.
            let _ = home.report(id, &time::now(), Attributes::new());
        }
    }
    Ok(())
}

/// What a toggle wants (`CoverEntity._get_toggle_function`,
/// `ClimateEntity.async_toggle`).
fn other_way_round(home: &Home, id: &str, state: &str, way: &Way) -> Wish {
    if id.starts_with("climate.") {
        return if state == "off" { Wish::On } else { Wish::Off };
    }
    let position = home.states().get(id).and_then(|state| {
        let position = state.attributes.get("current_position");
        position.and_then(Value::as_i64)
    });
    match state {
        "opening" | "closing" => Wish::Stop,
        "closed" => Wish::Open,
        _ if position == Some(100) => Wish::Close,
        _ if way.was_closing.load(Ordering::Relaxed) => Wish::Open,
        _ => Wish::Close,
    }
}

/// Whom a call is for, and what it wants.
fn read(domain: &str, service: &str, data: &Value) -> Result<(Whom, Asked), HassError> {
    let read = || {
        let none = Map::new();
        let fields = match data {
            Value::Null => &none,
            Value::Object(fields) => fields,
            _ => return Err("takes names with values".to_owned()),
        };
        let known: &[&str] = match service {
            "set_cover_position" => &["position"],
            "set_cover_tilt_position" => &["tilt_position"],
            "set_temperature" => &["temperature", "hvac_mode"],
            "set_hvac_mode" => &["hvac_mode"],
            "set_preset_mode" => &["preset_mode"],
            _ => &[],
        };
        let mut names = fields.keys().map(String::as_str);
        if let Some(name) = names.find(|name| *name != "entity_id" && !known.contains(name)) {
            return Err(format!("does not take `{name}`"));
        }
        let wish = match service {
            "open_cover" => Wish::Open,
            "close_cover" => Wish::Close,
            "stop_cover" => Wish::Stop,
            "set_cover_position" => Wish::Position(percent(fields, "position")?),
            "set_cover_tilt_position" => Wish::Slats(percent(fields, "tilt_position")?),
            "turn_on" => Wish::On,
            "turn_off" => Wish::Off,
            "set_temperature" => Wish::Temperature(within(fields, "temperature", LOWEST, HIGHEST)?),
            "set_hvac_mode" => Wish::Mode(text(fields, "hvac_mode")?),
            "set_preset_mode" => match text(fields, "preset_mode")?.as_str() {
                "eco" => Wish::Eco(true),
                "none" => Wish::Eco(false),
                _ => return Err("takes `eco` or `none` for `preset_mode`".to_owned()),
            },
            "lock" => Wish::Lock,
            "unlock" => Wish::Unlock,
            "press" => Wish::Press,
            _ => return Ok((whom(fields.get("entity_id"))?, Asked::Toggle)),
        };
        let mut wishes = vec![wish];
        if service == "set_temperature" && fields.contains_key("hvac_mode") {
            wishes.insert(0, Wish::Mode(text(fields, "hvac_mode")?));
        }
        Ok((whom(fields.get("entity_id"))?, Asked::Wishes(wishes)))
    };
    read().map_err(|why| HassError::ServiceValidationError(format!("{domain}.{service} {why}")))
}

fn whom(given: Option<&Value>) -> Result<Whom, String> {
    let given = given.ok_or("needs an `entity_id`")?;
    let wrong = |id: &Value| format!("cannot be for {id}, which is no entity id");
    let named: Vec<&str> = match given {
        Value::String(text) => match text.trim().to_lowercase().as_str() {
            "all" => return Ok(Whom::All),
            "none" => return Ok(Whom::These(BTreeSet::new())),
            _ => text.split(',').collect(),
        },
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
    ids.collect::<Result<_, _>>().map(Whom::These)
}

fn text(fields: &Map<String, Value>, name: &str) -> Result<String, String> {
    let text = match fields.get(name) {
        Some(Value::String(text)) => text.trim().to_owned(),
        // `off` without quotes is no text in a file.
        Some(Value::Bool(false)) => "off".to_owned(),
        _ => String::new(),
    };
    if text.is_empty() {
        Err(format!("needs a `{name}`"))
    } else {
        Ok(text)
    }
}

/// The number called `name`, which may be in quotes, from `least` to `most`.
fn within(fields: &Map<String, Value>, name: &str, least: f64, most: f64) -> Result<f64, String> {
    let given = fields
        .get(name)
        .ok_or_else(|| format!("needs a `{name}`"))?;
    let number = given
        .as_f64()
        .or_else(|| given.as_str()?.trim().parse().ok());
    number
        .filter(|number| (least..=most).contains(number))
        .ok_or_else(|| format!("takes {least} to {most} for `{name}`"))
}

/// The whole percent in the number called `name`, without what is behind the
/// point.
fn percent(fields: &Map<String, Value>, name: &str) -> Result<u8, String> {
    let number = within(fields, name, 0.0, 100.0)?;
    let whole = (0..=100).rev().find(|whole| f64::from(*whole) <= number);
    Ok(whole.unwrap_or(0))
}
