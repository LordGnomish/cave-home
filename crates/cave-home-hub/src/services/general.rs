// SPDX-License-Identifier: Apache-2.0
//! `homeassistant.turn_on`, `turn_off` and `toggle`: the service of that name
//! of whatever it is for (`_async_handle_turn_service`,
//! `components/homeassistant/services.py`).
//!
//! What else a call says, how bright or how slowly say, is for each kind of
//! device among them. A kind that the call names is told all of it, and refuses
//! what it does not take. One that is only found through a room or a device is
//! told what it takes: a lamp that cannot be dimmed hangs on a `switch` in this
//! home, and goes on with the others in its room. What none of them takes is a
//! slip, and then nobody is asked. What no kind of device takes at all is one in
//! every home, so that is said before there is a call, and a rule with it does
//! not have to run first.
//!
//! Whoever switches a room on means its lamps and not its scenes, of which the
//! last one would win, nor a script or the siren. Those go on by their names alone
//! ([`BY_NAME`]).

use super::target::{ENTITY_ID, Named, TARGETS, Target};
use super::{KINDS, find, invalid, named_values, running};
use crate::home::Inner;
use cave_home_automation::service::{Service, ServiceResponse, service_handler};
use cave_home_automation::{HassError, HassResult, ServiceCall, ServiceRegistry, SupportsResponse};
use futures::future::join_all;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::mem::take;
use std::sync::{Arc, Weak};

/// The domain of the services that pass a call on to the others.
const GENERAL: &str = "homeassistant";

const SERVICES: [&str; 3] = ["turn_on", "turn_off", "toggle"];

/// What has an effect of its own when it goes on. In Home Assistant all of it goes
/// on with the room.
const BY_NAME: [&str; 3] = ["scene", "script", "siren"];

/// Whether `domain.name` is one of these.
pub fn is_own(domain: &str, name: &str) -> bool {
    domain == GENERAL && SERVICES.contains(&name)
}

pub fn register(services: &ServiceRegistry, home: &Weak<Inner>) {
    for service in SERVICES {
        let (asked, called) = (home.clone(), home.clone());
        services.register(
            GENERAL,
            service,
            service_handler(move |call| pass_on(called.clone(), call)),
            Some(Arc::new(move |data| {
                checked(&running(&asked)?.services, service, data)
            })),
            SupportsResponse::None,
        );
    }
}

/// The `data` of a call, with whom it is for in one form, and what else there
/// is as it is, for the service it is passed on to.
///
/// # Errors
/// There is something in it that no kind of device takes.
fn checked(services: &ServiceRegistry, service: &str, data: &Value) -> HassResult<Value> {
    let refused = |why: String| invalid(GENERAL, service, &why);
    let mut fields = named_values(data).map_err(refused)?;
    match Target::read(&fields).map_err(refused)? {
        // Everything there is, of every domain: nobody means that.
        Some(target) if target.is_all() => {
            return Err(refused("cannot be for `all`".to_owned()));
        }
        Some(target) => target.write(&mut fields),
        None => {}
    }
    let mut fields_and_values = fields.iter();
    let slip = fields_and_values.find_map(|(name, value)| slip(services, service, name, value));
    slip.map_or_else(|| Ok(Value::Object(fields)), Err)
}

/// The error for the field `name` of a call, `None` if `service` of some kind of
/// device takes it.
fn slip(services: &ServiceRegistry, service: &str, name: &str, value: &Value) -> Option<HassError> {
    let mut own = KINDS.iter().filter_map(|kind| find(kind.domain, service));
    if TARGETS.contains(&name) || own.any(|own| own.knows(name)) {
        return None;
    }
    let mut why = Vec::new();
    let others = services.services().into_values();
    for other in others.filter_map(|mut own| own.remove(service)) {
        if super::is_own(&other.domain, service) {
            continue;
        }
        let refused = refusal(&other, name, value)?;
        // It takes the field, and not this value.
        if refused != does_not_take(&other.domain, service, name) {
            why.push(refused);
        }
    }
    why.sort();
    if why.is_empty() {
        why.push(does_not_take(GENERAL, service, name));
    }
    Some(HassError::ServiceValidationError(why.join("; ")))
}

fn does_not_take(domain: &str, service: &str, name: &str) -> String {
    format!("{domain}.{service} does not take `{name}`")
}

fn is_for_nobody(call: &str) {
    tracing::error!(target: "cave_home_hub", "{call} is for no entity");
}

/// Carry out a call: the same service of each domain, for the entities of that
/// domain.
async fn pass_on(home: Weak<Inner>, call: ServiceCall) -> HassResult<ServiceResponse> {
    let service = call.service.as_str();
    let refused = |why: String| invalid(GENERAL, service, &why);
    let name = |home: &Inner| home.callers.call(GENERAL, service, &call.context);
    let mut fields = named_values(&call.data).map_err(refused)?;
    let Some(target) = Target::read(&fields).map_err(refused)? else {
        let home = running(&home)?;
        is_for_nobody(&name(&home));
        return Ok(None);
    };
    let (services, entities, found, name) = {
        let home = running(&home)?;
        let mut found = target.found(&home);
        let mut entities = take(&mut found.entities);
        entities.retain(|id, is_named| *is_named || home.is_available(id));
        found.left_out.retain(|id| home.is_available(id));
        (home.services.clone(), entities, found, name(&home))
    };
    // Here and once, and not again by each kind of device.
    found.say(|| name.clone());
    found.known.write(&mut fields);
    let is_switched = |id: &String| services.has_service(domain_of(id), service);
    let is_said = !found.is_whole()
        || entities.values().any(|is_named| *is_named)
        || found.left_out.iter().any(is_switched);
    let shares = shares(&services, (service, &name), &fields, entities)?;
    if shares.is_empty() && !is_said {
        match found.places() {
            places if places.is_empty() => is_for_nobody(&name),
            places => tracing::warn!(
                target: "cave_home_hub",
                "{name} for {places}: there is nothing that can be switched"
            ),
        }
    }
    let calls = shares.into_iter().map(|(domain, data)| {
        let (services, context) = (&services, Some(call.context.clone()));
        async move {
            let data = Some(Value::Object(data));
            services.call(&domain, service, data, context, false).await
        }
    });
    // All of them, and only then what went wrong with whom.
    let failed = join_all(calls).await.into_iter().filter_map(Result::err);
    let mut failed: Vec<HassError> = failed.collect();
    if failed.len() > 1 {
        let failed: Vec<String> = failed.into_iter().map(why).collect();
        return Err(HassError::Other(failed.join("; ")));
    }
    failed.pop().map_or(Ok(None), Err)
}

/// What `service` of each domain is told that has entities in `found`: all
/// `fields`, or those it takes if none of its entities is named. Of what goes on
/// [`BY_NAME`] only those that are named are told anything. `call` is for the log.
///
/// # Errors
/// There is a field that none of them is told.
fn shares(
    services: &ServiceRegistry,
    (service, call): (&str, &str),
    fields: &Map<String, Value>,
    found: Named,
) -> HassResult<Vec<(String, Map<String, Value>)>> {
    // The ones that are named, by domain, and whether it has others in the rooms or
    // devices.
    let mut by_domain: BTreeMap<String, (Vec<String>, bool)> = BTreeMap::new();
    for (id, is_named) in found {
        let (ids, has_others) = by_domain.entry(domain_of(&id).to_owned()).or_default();
        if is_named {
            ids.push(id);
        } else {
            *has_others = true;
        }
    }
    let known = services.services();
    // Which field somebody is not told, and why.
    let (mut shares, mut left_out) = (Vec::new(), Vec::new());
    for (domain, (ids, has_others)) in by_domain {
        // To itself it would pass it on for ever.
        let own = known.get(&domain).filter(|_| domain != GENERAL);
        let Some(own) = own.and_then(|own| own.get(service)) else {
            if !ids.is_empty() {
                tracing::warn!(
                    target: "cave_home_hub",
                    "{call} is not possible for {}",
                    ids.join(", ")
                );
            }
            continue;
        };
        let is_by_name = service != "turn_off" && BY_NAME.contains(&domain.as_str());
        if is_by_name && ids.is_empty() {
            continue;
        }
        // The rooms and devices stay if there is somebody of this kind: the service
        // finds what it can ask there. Of a rule they say nothing, and its services
        // do not take them.
        let mut share = fields.clone();
        if is_by_name || !has_others {
            share.retain(|name, _| !TARGETS.contains(&name.as_str()));
        }
        if ids.is_empty() {
            share.remove(ENTITY_ID);
            for (name, value) in fields {
                if let Some(why) = refusal(own, name, value) {
                    share.remove(name);
                    left_out.push((name, why));
                }
            }
        } else {
            share.insert(ENTITY_ID.to_owned(), ids.into());
        }
        shares.push((domain, share));
    }
    let is_told = |name: &str| shares.iter().any(|(_, share)| share.contains_key(name));
    if let Some((slip, _)) = left_out.iter().find(|(name, _)| !is_told(name)) {
        let why = left_out.iter().filter(|(name, _)| name == slip);
        let why: Vec<&str> = why.map(|(_, why)| why.as_str()).collect();
        return Err(HassError::ServiceValidationError(why.join("; ")));
    }
    Ok(shares)
}

/// What stands before the dot of an entity id.
fn domain_of(id: &str) -> &str {
    id.split_once('.').map_or("", |(domain, _)| domain)
}

/// Why `service` does not take the field `name`, `None` if it does.
///
/// Of a service that another crate offers only that crate knows it, so it is
/// asked with the `value`, and for nobody.
fn refusal(service: &Service, name: &str, value: &Value) -> Option<String> {
    if TARGETS.contains(&name) {
        return None;
    }
    let (domain, named) = (&service.domain, &service.name);
    if let Some(own) = find(domain, named) {
        return (!own.knows(name)).then(|| does_not_take(domain, named, name));
    }
    let check = service.schema.as_ref()?;
    let refused = check(&json!({ ENTITY_ID: [], name: value })).err();
    refused.map(why)
}

/// What `error` says, without what kind of error it is.
fn why(error: HassError) -> String {
    match error {
        HassError::ServiceValidationError(why) => why,
        other => other.to_string(),
    }
}
