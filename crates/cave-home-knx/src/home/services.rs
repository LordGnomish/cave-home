// SPDX-License-Identifier: Apache-2.0
//! The services for blinds, thermostats and scenes, which the home itself has
//! not: it knows `light` and `switch`.
//!
//! They have the names and take the values of Home Assistant
//! (`components/{cover,climate,scene}/__init__.py`, release 2026.5.2), and for
//! the rest they behave as those of the home: an entity that is not there or not
//! available is left out and named in the log, something a service does not take
//! is an error before anybody is asked, and all things are asked at the same
//! time.
//!
//! If somebody else has registered such a service before, what is not on this
//! bus is passed on to them, and they have it back when this ends.

use super::orders::{Failed, Way};
use super::thing::{Refusal, Wish};
use crate::LOG;
use cave_home_automation::service::{Service, service_handler};
use cave_home_automation::state::valid_entity_id;
use cave_home_automation::{ServiceCall, SupportsResponse};
use cave_home_hub::{HassError, ServiceRegistry};
use futures::future::join_all;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const ENTITY_ID: &str = "entity_id";
const ALL: &str = "all";

/// The domains and what each of their services is called.
const SERVICES: [(&str, &[&str]); 3] = [
    (
        "cover",
        &[
            "open_cover",
            "close_cover",
            "stop_cover",
            "toggle",
            "set_cover_position",
            "open_cover_tilt",
            "close_cover_tilt",
            "stop_cover_tilt",
            "toggle_cover_tilt",
            "set_cover_tilt_position",
        ],
    ),
    (
        "climate",
        &[
            "turn_on",
            "turn_off",
            "toggle",
            "set_temperature",
            "set_hvac_mode",
            "set_preset_mode",
        ],
    ),
    ("scene", &["turn_on"]),
];

/// The things that take these services.
pub struct Things {
    /// The place of each, by its entity id.
    pub places: HashMap<String, usize>,
    pub way: Way,
    /// Whether the bus is there.
    pub is_up: Arc<AtomicBool>,
}

/// The services, for as long as this lives.
pub struct Services {
    registry: Arc<ServiceRegistry>,
    /// What was put there, and what was there before.
    placed: Vec<(Service, Option<Service>)>,
}

impl Drop for Services {
    fn drop(&mut self) {
        for (own, before) in self.placed.drain(..) {
            let there = find(&self.registry, &own.domain, &own.name);
            let is_own = there.is_some_and(|there| Arc::ptr_eq(&there.handler, &own.handler));
            // Whoever came later passes on to this one, which has nothing any
            // more.
            if !is_own {
                continue;
            }
            match before {
                Some(before) => put(&self.registry, &before),
                None => self.registry.remove(&own.domain, &own.name),
            }
        }
    }
}

fn find(registry: &ServiceRegistry, domain: &str, name: &str) -> Option<Service> {
    registry.services().get(domain)?.get(name).cloned()
}

fn put(registry: &ServiceRegistry, service: &Service) {
    let Service {
        domain,
        name,
        handler,
        schema,
        supports_response,
    } = service.clone();
    registry.register(&domain, &name, handler, schema, supports_response);
}

impl Services {
    /// Have the services of those domains that `things` has something of.
    pub fn register(registry: Arc<ServiceRegistry>, things: &Arc<Things>) -> Self {
        let mut placed = Vec::new();
        for (domain, names) in SERVICES {
            let prefix = format!("{domain}.");
            if !things.places.keys().any(|id| id.starts_with(&prefix)) {
                continue;
            }
            for name in names {
                let before = find(&registry, domain, name);
                let own = service(domain, name, things.clone(), before.clone());
                put(&registry, &own);
                placed.push((own, before));
            }
        }
        Self { registry, placed }
    }
}

fn service(
    domain: &'static str,
    name: &'static str,
    things: Arc<Things>,
    before: Option<Service>,
) -> Service {
    let (for_schema, others) = (things.clone(), before.clone());
    Service {
        domain: domain.to_owned(),
        name: name.to_owned(),
        handler: service_handler(move |call| {
            let (things, before) = (things.clone(), before.clone());
            async move { run(&things, call, before).await.map(|()| None) }
        }),
        schema: Some(Arc::new(move |data| {
            let ids = Ids::read(data).map_err(|why| invalid(domain, name, &why))?;
            let (own, other) = ids.split(domain, &for_schema);
            match &others {
                // Others know better what theirs take.
                Some(_) if own.is_empty() && other.is_some() => Ok(data.clone()),
                _ => wish(domain, name, data)
                    .map(|_| data.clone())
                    .map_err(|why| invalid(domain, name, &why)),
            }
        })),
        supports_response: SupportsResponse::None,
    }
}

fn invalid(domain: &str, name: &str, why: &str) -> HassError {
    HassError::ServiceValidationError(format!("{domain}.{name} {why}"))
}

/// Ask everything a call is for.
async fn run(things: &Things, call: ServiceCall, before: Option<Service>) -> Result<(), HassError> {
    let ServiceCall {
        domain, service, ..
    } = &call;
    let ids = Ids::read(&call.data).map_err(|why| invalid(domain, service, &why))?;
    let (own, other) = ids.split(domain, things);
    let mut missing = Vec::new();
    let mut asked = Vec::new();
    if !own.is_empty() {
        let wish =
            wish(domain, service, &call.data).map_err(|why| invalid(domain, service, &why))?;
        let is_up = things.is_up.load(Ordering::Relaxed);
        for (id, place) in own {
            if is_up {
                let answer = things.way.ask(place, wish.clone());
                asked.push(async move { (id, answer.await) });
            } else if other.as_ref().is_none_or(Value::is_array) {
                missing.push(id);
            }
        }
    }
    if let (None, Some(Value::Array(ids))) = (&before, &other) {
        missing.extend(ids.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    let passed_on = async {
        match (before, &other) {
            (Some(before), Some(other)) => {
                let mut call = call.clone();
                call.data[ENTITY_ID] = other.clone();
                if let Some(schema) = &before.schema {
                    call.data = schema(&call.data)?;
                }
                (before.handler)(call).await.map(|_| ())
            }
            _ => Ok(()),
        }
    };
    let (answers, passed_on) = futures::join!(join_all(asked), passed_on);
    if !missing.is_empty() {
        tracing::warn!(
            target: LOG,
            "{domain}.{service}: {} missing or not available",
            missing.join(", ")
        );
    }
    let failed: Vec<(String, Failed)> = answers
        .into_iter()
        .filter_map(|(id, answer)| Some((id, answer.err()?)))
        .collect();
    let is_wrong = |failed: &Failed| matches!(failed, Failed::Refused(Refusal::Wrong(_)));
    let words: Vec<String> = failed
        .iter()
        .map(|(id, why)| format!("{id}: {why}"))
        .collect();
    if failed.is_empty() {
        passed_on
    } else if failed.iter().all(|(_, why)| is_wrong(why)) {
        Err(HassError::ServiceValidationError(words.join("; ")))
    } else {
        Err(HassError::Other(words.join("; ")))
    }
}

/// Whom a call is for.
enum Ids {
    All,
    These(Vec<String>),
}

impl Ids {
    fn read(data: &Value) -> Result<Self, String> {
        let given = data
            .get(ENTITY_ID)
            .ok_or_else(|| format!("needs an `{ENTITY_ID}`"))?;
        let wrong = |id: &Value| format!("cannot be for {id}, which is no entity id");
        let named: Vec<&str> = match given {
            Value::String(text) if text.trim().eq_ignore_ascii_case(ALL) => return Ok(Self::All),
            Value::String(text) if text.trim().eq_ignore_ascii_case("none") => Vec::new(),
            Value::String(text) => text.split(',').collect(),
            Value::Array(list) => list
                .iter()
                .map(|id| id.as_str().ok_or_else(|| wrong(id)))
                .collect::<Result<_, _>>()?,
            other => return Err(wrong(other)),
        };
        let mut ids: Vec<String> = Vec::new();
        for id in named {
            let id = id.trim().to_lowercase();
            if !valid_entity_id(&id) {
                return Err(wrong(&Value::String(id)));
            }
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Ok(Self::These(ids))
    }

    /// Those that are here, with their places, and what is left for others.
    fn split(self, domain: &str, things: &Things) -> (Vec<(String, usize)>, Option<Value>) {
        match self {
            Self::All => {
                let prefix = format!("{domain}.");
                let all = things.places.iter();
                let mut own: Vec<(String, usize)> = all
                    .filter(|(id, _)| id.starts_with(&prefix))
                    .map(|(id, place)| (id.clone(), *place))
                    .collect();
                own.sort_unstable();
                (own, Some(json!(ALL)))
            }
            Self::These(ids) => {
                let (mut own, mut other) = (Vec::new(), Vec::new());
                for id in ids {
                    let place = things.places.get(&id).filter(|_| {
                        let of = id.split_once('.').map(|(domain, _)| domain);
                        of == Some(domain)
                    });
                    match place {
                        Some(place) => own.push((id, *place)),
                        None => other.push(id),
                    }
                }
                (own, (!other.is_empty()).then(|| json!(other)))
            }
        }
    }
}

/// What the service `domain.name` wants, with the values in `data`.
fn wish(domain: &str, name: &str, data: &Value) -> Result<Wish, String> {
    let none = Map::new();
    let fields = data.as_object().unwrap_or(&none);
    let known: &[&str] = match name {
        "set_cover_position" => &["position"],
        "set_cover_tilt_position" => &["tilt_position"],
        "set_temperature" => &["temperature", "hvac_mode"],
        "set_hvac_mode" => &["hvac_mode"],
        "set_preset_mode" => &["preset_mode"],
        // A scene on the bus knows no transition, as in Home Assistant.
        "turn_on" if domain == "scene" => &["transition"],
        _ => &[],
    };
    let mut names = fields.keys().map(String::as_str);
    if let Some(field) = names.find(|field| *field != ENTITY_ID && !known.contains(field)) {
        return Err(format!("does not take `{field}`"));
    }
    let given = |field: &str| {
        let value = fields.get(field).filter(|value| !value.is_null());
        value.ok_or_else(|| format!("needs a `{field}`"))
    };
    let part = |field: &str| {
        let number = number(given(field)?);
        let mut all = 0..=100_u8;
        let part = all.find(|part| number == Some(f64::from(*part)));
        part.ok_or_else(|| format!("takes 0 to 100 for `{field}`"))
    };
    let word = |field: &str| match given(field)? {
        Value::String(word) => Ok(word.trim().to_lowercase()),
        _ => Err(format!("takes a word for `{field}`")),
    };
    Ok(match name {
        "open_cover" => Wish::Open,
        "close_cover" => Wish::Close,
        "stop_cover" | "stop_cover_tilt" => Wish::Stop,
        "toggle" => Wish::Toggle,
        "set_cover_position" => Wish::Position(part("position")?),
        "open_cover_tilt" => Wish::OpenTilt,
        "close_cover_tilt" => Wish::CloseTilt,
        "toggle_cover_tilt" => Wish::ToggleTilt,
        "set_cover_tilt_position" => Wish::TiltPosition(part("tilt_position")?),
        "turn_on" => Wish::On { brightness: None },
        "turn_off" => Wish::Off,
        "set_temperature" => Wish::Temperature {
            degrees: number(given("temperature")?)
                .ok_or_else(|| "takes a number for `temperature`".to_owned())?,
            mode: fields
                .get("hvac_mode")
                .map(|_| word("hvac_mode"))
                .transpose()?,
        },
        "set_hvac_mode" => Wish::Mode(word("hvac_mode")?),
        "set_preset_mode" => Wish::Preset(word("preset_mode")?),
        other => return Err(format!("is no service: `{other}`")),
    })
}

/// The number that `value` is, or that is written in it: a file may have it in
/// quotes.
fn number(value: &Value) -> Option<f64> {
    let number = match value {
        Value::String(text) => text.trim().parse().ok(),
        value => value.as_f64(),
    };
    number.filter(|number: &f64| number.is_finite())
}
