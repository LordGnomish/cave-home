// SPDX-License-Identifier: Apache-2.0
//! The services of the home: `turn_on`, `turn_off` and `toggle` for `light`
//! and `switch`, and the general ones of `homeassistant`.
//!
//! A service asks devices and never sets a state: the state changes when a
//! device reports it. For the rest they behave as in Home Assistant, release
//! 2026.5.2 (`helpers/service.py`, `helpers/config_validation.py`, and
//! `__init__.py` of the components `light`, `switch` and `homeassistant`):
//!
//! - `entity_id` is one id, several with commas between them, or a list, in
//!   small letters or not; `all` alone is every entity of the domain, `none`
//!   is nobody.
//! - Of the entities that are named, those that do not exist, belong to
//!   another domain or are not available are left out. The log names them, and
//!   the call goes on for the others.
//! - Something a service does not take, a value it cannot use or no
//!   `entity_id` at all is an error; there has been no call then.
//! - The devices are asked at the same time. If one of them could not be, the
//!   others have been all the same, and the call returns the error.
//! - The general services pass a call on to the domains of its entities, and
//!   leave out what has no such service.
//!
//! `light.turn_on` and `light.toggle` take `brightness` or `brightness_pct`, a
//! number or text with one in it. What else Home Assistant has, colours,
//! transitions and effects, and rooms or devices in the place of entities, is
//! refused like anything unknown, so that nobody takes it for done.

use crate::command::{Command, TurnOn};
use crate::home::Inner;
use crate::{Control, ControlError, Refused};
use cave_home_automation::service::{ServiceResponse, service_handler};
use cave_home_automation::state::valid_entity_id;
use cave_home_automation::{HassError, HassResult, ServiceCall, ServiceRegistry, SupportsResponse};
use futures::future::join_all;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU8;
use std::sync::{Arc, Weak};

const LIGHT: &str = "light";
const SWITCH: &str = "switch";
/// The domain of the services that pass a call on to the others.
const GENERAL: &str = "homeassistant";

const TURN_ON: &str = "turn_on";
const TURN_OFF: &str = "turn_off";
const TOGGLE: &str = "toggle";

const ENTITY_ID: &str = "entity_id";
const BRIGHTNESS: &str = "brightness";
const BRIGHTNESS_PCT: &str = "brightness_pct";

/// `entity_id` for every entity of the domain.
const ALL: &str = "all";

/// Register the services of `home` with `services`.
pub fn register(services: &ServiceRegistry, home: &Weak<Inner>) {
    for service in [TURN_ON, TURN_OFF, TOGGLE] {
        for domain in [LIGHT, SWITCH] {
            let home = home.clone();
            services.register(
                domain,
                service,
                service_handler(move |call| ask(home.clone(), call)),
                Some(Arc::new(move |data| {
                    checked(domain, service, data).map_err(|why| invalid(domain, service, &why))
                })),
                SupportsResponse::None,
            );
        }
        let home = home.clone();
        services.register(
            GENERAL,
            service,
            service_handler(move |call| pass_on(home.clone(), call)),
            Some(Arc::new(move |data| {
                checked_ids(data).map_err(|why| invalid(GENERAL, service, &why))
            })),
            SupportsResponse::None,
        );
    }
}

/// The error for a call of `domain.service` that is none.
fn invalid(domain: &str, service: &str, why: &str) -> HassError {
    HassError::ServiceValidationError(format!("{domain}.{service} {why}"))
}

/// The `data` of a call of `domain.service`, in the form [`commands`] reads:
/// `entity_id` is [`ALL`] or a list, `brightness` 0 to 255 or not there.
fn checked(domain: &str, service: &str, data: &Value) -> Result<Value, String> {
    let fields = fields(data)?;
    let known: &[&str] = if domain == LIGHT && service != TURN_OFF {
        &[ENTITY_ID, BRIGHTNESS, BRIGHTNESS_PCT]
    } else {
        &[ENTITY_ID]
    };
    if let Some(name) = fields.keys().find(|name| !known.contains(&name.as_str())) {
        return Err(format!("does not take `{name}`"));
    }
    let given = fields
        .get(ENTITY_ID)
        .ok_or_else(|| format!("needs an `{ENTITY_ID}`"))?;
    let ids = match given.as_str().map(str::to_lowercase).as_deref() {
        Some(ALL) => json!(ALL),
        Some("none") => json!([]),
        _ => json!(entity_ids(given)?),
    };
    let mut checked = Map::new();
    checked.insert(ENTITY_ID.to_owned(), ids);
    if let Some(brightness) = brightness(&fields)? {
        checked.insert(BRIGHTNESS.to_owned(), json!(brightness));
    }
    Ok(Value::Object(checked))
}

/// The `data` of a call of a general service: a list of ids if there is one,
/// and what else there is as it is, for the service it is passed on to.
fn checked_ids(data: &Value) -> Result<Value, String> {
    let mut fields = fields(data)?;
    if let Some(ids) = fields.get_mut(ENTITY_ID) {
        *ids = json!(entity_ids(ids)?);
    }
    Ok(Value::Object(fields))
}

/// The names and values in `data`. A call without any has none.
fn fields(data: &Value) -> Result<Map<String, Value>, String> {
    match data {
        Value::Null => Ok(Map::new()),
        Value::Object(fields) => Ok(fields.clone()),
        _ => Err("takes names with values".to_owned()),
    }
}

/// The entity ids in `given`, each of them once.
fn entity_ids(given: &Value) -> Result<Vec<String>, String> {
    let named: Vec<&str> = match given {
        Value::String(text) => text.split(',').map(str::trim).collect(),
        Value::Array(list) => list
            .iter()
            .map(|id| id.as_str().ok_or_else(|| no_entity_id(id)))
            .collect::<Result<_, _>>()?,
        other => return Err(no_entity_id(other)),
    };
    let mut ids = Vec::new();
    for id in named {
        let id = id.to_lowercase();
        if !valid_entity_id(&id) {
            return Err(no_entity_id(&json!(id)));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

fn no_entity_id(value: &Value) -> String {
    format!("cannot be for {value}, which is no entity id")
}

/// The brightness in `fields`, from 0 to 255.
fn brightness(fields: &Map<String, Value>) -> Result<Option<u8>, String> {
    let given = |name: &str| {
        let value = fields.get(name).map(|value| {
            number(value, name == BRIGHTNESS).ok_or_else(|| format!("takes a number for `{name}`"))
        });
        value.transpose()
    };
    match (given(BRIGHTNESS)?, given(BRIGHTNESS_PCT)?) {
        (None, None) => Ok(None),
        (Some(value), None) => Ok(Some(whole(value))),
        (None, Some(part)) if (0.0..=100.0).contains(&part) => {
            // As Python rounds: from the middle to the even neighbour.
            Ok(Some(whole((255.0 * part / 100.0).round_ties_even())))
        }
        (None, Some(_)) => Err(format!("takes 0 to 100 for `{BRIGHTNESS_PCT}`")),
        (Some(_), Some(_)) => Err(format!("takes either `{BRIGHTNESS}` or `{BRIGHTNESS_PCT}`")),
    }
}

/// The number that `value` is, or that is written in it: a file may have it in
/// quotes. As in Python, text for a whole number has no point in it.
fn number(value: &Value, is_whole: bool) -> Option<f64> {
    let Some(text) = value.as_str().map(str::trim) else {
        return value.as_f64();
    };
    if is_whole {
        text.parse::<i128>().ok()?;
    }
    text.parse().ok()
}

/// `value` without what is behind the point, 0 or 255 if it is beyond.
fn whole(value: f64) -> u8 {
    (0..=u8::MAX)
        .rev()
        .find(|whole| f64::from(*whole) <= value)
        .unwrap_or(0)
}

/// What one device is asked for.
struct Asked {
    entity_id: String,
    control: Arc<dyn Control>,
    command: Command,
}

/// Carry out a call of a service of `light` or `switch`.
async fn ask(home: Weak<Inner>, call: ServiceCall) -> HassResult<ServiceResponse> {
    // The home is not held while the devices are asked.
    let commands = commands(&*running(&home)?, &call)?;
    let answers = join_all(commands.into_iter().map(|asked| async move {
        let answer = asked.control.command(asked.command).await;
        answer.map_err(|error| format!("{}: {error}", asked.entity_id))
    }))
    .await;
    let failed: Vec<String> = answers.into_iter().filter_map(Result::err).collect();
    if failed.is_empty() {
        Ok(None)
    } else {
        Err(HassError::Other(failed.join("; ")))
    }
}

/// The devices that `call` is for, and what each of them is asked for.
fn commands(home: &Inner, call: &ServiceCall) -> HassResult<Vec<Asked>> {
    // A toggle goes by the state, which must not change meanwhile.
    let _turn = home.turn().map_err(HassError::msg)?;
    let brightness = call.data[BRIGHTNESS]
        .as_u64()
        .and_then(|value| u8::try_from(value).ok());
    let ask_for = |entity_id: &str, control: &Arc<dyn Control>| {
        let is_on = || home.states.is_state(entity_id, "on");
        let command = match call.service.as_str() {
            TURN_OFF => Command::OFF,
            TOGGLE if is_on() => Command::OFF,
            // On with no light at all is off.
            _ if brightness == Some(0) => Command::OFF,
            _ => Command::TurnOn(TurnOn {
                brightness: brightness.and_then(NonZeroU8::new),
                ..TurnOn::default()
            }),
        };
        Asked {
            entity_id: entity_id.to_owned(),
            control: control.clone(),
            command,
        }
    };
    let is_there = |entity_id: &str| {
        let domain = entity_id.split_once('.').map(|(domain, _)| domain);
        domain == Some(call.domain.as_str()) && home.is_available(entity_id)
    };

    let adapters = home.adapters.lock();
    let Some(named) = call.data[ENTITY_ID].as_array() else {
        // All of them that can be asked.
        let mut all: Vec<Asked> = adapters
            .iter()
            .filter(|(id, _)| is_there(id))
            .filter_map(|(id, control)| Some(ask_for(id, control.as_ref()?)))
            .collect();
        all.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
        return Ok(all);
    };
    let mut commands = Vec::new();
    let mut missing = Vec::new();
    for id in named.iter().filter_map(Value::as_str) {
        match adapters.get(id).filter(|_| is_there(id)) {
            Some(Some(control)) => commands.push(ask_for(id, control)),
            Some(None) => {
                let error = ControlError::NotSupported;
                return Err(HassError::Other(format!("{id}: {error}")));
            }
            None => missing.push(id),
        }
    }
    if !missing.is_empty() {
        tracing::warn!(
            target: "cave_home_hub",
            "{}.{}: {} missing or not available",
            call.domain,
            call.service,
            missing.join(", ")
        );
    }
    Ok(commands)
}

/// Carry out a call of a general service: the same service of each domain,
/// for the entities of that domain.
async fn pass_on(home: Weak<Inner>, call: ServiceCall) -> HassResult<ServiceResponse> {
    let services = running(&home)?.services.clone();
    let mut by_domain: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for id in call.data[ENTITY_ID].as_array().into_iter().flatten() {
        let id = id.as_str().unwrap_or_default();
        let domain = id.split_once('.').map_or("", |(domain, _)| domain);
        let ids = by_domain.entry(domain.to_owned()).or_default();
        ids.insert(id.to_owned());
    }
    if by_domain.is_empty() {
        tracing::error!(
            target: "cave_home_hub",
            "{GENERAL}.{} is for no entity",
            call.service
        );
        return Ok(None);
    }
    let mut calls = Vec::new();
    for (domain, ids) in by_domain {
        // To itself it would pass it on for ever.
        if domain == GENERAL || !services.has_service(&domain, &call.service) {
            let ids: Vec<String> = ids.into_iter().collect();
            tracing::warn!(
                target: "cave_home_hub",
                "{GENERAL}.{} is not possible for {}",
                call.service,
                ids.join(", ")
            );
            continue;
        }
        let mut data = call.data.clone();
        data[ENTITY_ID] = json!(ids);
        let (services, service) = (services.clone(), call.service.clone());
        let context = Some(call.context.clone());
        calls.push(async move {
            services
                .call(&domain, &service, Some(data), context, false)
                .await
        });
    }
    // All of them, and only then the error of one.
    for answer in join_all(calls).await {
        answer?;
    }
    Ok(None)
}

/// The home, unless it is gone.
fn running(home: &Weak<Inner>) -> HassResult<Arc<Inner>> {
    home.upgrade()
        .ok_or_else(|| HassError::msg(Refused::Stopped))
}
