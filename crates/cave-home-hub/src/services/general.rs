// SPDX-License-Identifier: Apache-2.0
//! `homeassistant.turn_on`, `turn_off` and `toggle`: the service of that name
//! of whatever it is for (`async_handle_turn_service`,
//! `components/homeassistant/__init__.py`).
//!
//! What else a call says, how bright or how slowly say, is for each kind of
//! device among them. A kind that the call names is told all of it, and refuses
//! what it does not take. One that is only found through a room or a device is
//! told what it takes: a lamp that cannot be dimmed hangs on a `switch` in this
//! home, and goes on with the others in its room. What none of them takes is a
//! slip, and then nobody is asked.

use super::target::{ENTITY_ID, Named, TARGETS, Target};
use super::{find, invalid, named_values, running};
use crate::home::Inner;
use cave_home_automation::service::{Service, ServiceResponse, service_handler};
use cave_home_automation::{HassError, HassResult, ServiceCall, ServiceRegistry, SupportsResponse};
use futures::future::join_all;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

/// The domain of the services that pass a call on to the others.
const GENERAL: &str = "homeassistant";

const SERVICES: [&str; 3] = ["turn_on", "turn_off", "toggle"];

/// Whether `domain.name` is one of these.
pub fn is_own(domain: &str, name: &str) -> bool {
    domain == GENERAL && SERVICES.contains(&name)
}

pub fn register(services: &ServiceRegistry, home: &Weak<Inner>) {
    for service in SERVICES {
        let home = home.clone();
        services.register(
            GENERAL,
            service,
            service_handler(move |call| pass_on(home.clone(), call)),
            Some(Arc::new(move |data| {
                checked(data).map_err(|why| invalid(GENERAL, service, &why))
            })),
            SupportsResponse::None,
        );
    }
}

/// The `data` of a call, with whom it is for in one form, and what else there
/// is as it is, for the service it is passed on to.
fn checked(data: &Value) -> Result<Value, String> {
    let mut fields = named_values(data)?;
    match Target::read(&fields)? {
        // Everything there is, of every domain: nobody means that.
        Some(Target::All) => return Err("cannot be for `all`".to_owned()),
        Some(target) => target.write(&mut fields),
        None => {}
    }
    Ok(Value::Object(fields))
}

/// Carry out a call: the same service of each domain, for the entities of that
/// domain.
async fn pass_on(home: Weak<Inner>, call: ServiceCall) -> HassResult<ServiceResponse> {
    let service = call.service.as_str();
    let refused = |why: String| invalid(GENERAL, service, &why);
    let fields = named_values(&call.data).map_err(refused)?;
    let target = Target::read(&fields).map_err(refused)?;
    let (services, found) = {
        let home = running(&home)?;
        let found = target.as_ref().map(|target| target.entities(&home).0);
        (home.services.clone(), found.flatten().unwrap_or_default())
    };
    if found.is_empty() {
        tracing::error!(target: "cave_home_hub", "{GENERAL}.{service} is for no entity");
        return Ok(None);
    }
    let shares = shares(&services, service, &fields, found)?;
    let calls = shares.into_iter().map(|(domain, data)| {
        let (services, context) = (&services, Some(call.context.clone()));
        async move {
            let data = Some(Value::Object(data));
            services.call(&domain, service, data, context, false).await
        }
    });
    // All of them, and only then the error of one.
    for answer in join_all(calls).await {
        answer?;
    }
    Ok(None)
}

/// What `service` of each domain is told that has entities in `found`: all
/// `fields`, or those it takes if none of its entities is named.
///
/// # Errors
/// There is a field that none of them is told.
fn shares(
    services: &ServiceRegistry,
    service: &str,
    fields: &Map<String, Value>,
    found: Named,
) -> HassResult<Vec<(String, Map<String, Value>)>> {
    // The ones that are named, by domain. A domain without any has some in the
    // rooms or devices.
    let mut by_domain: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, is_named) in found {
        let domain = id.split_once('.').map_or("", |(domain, _)| domain);
        let ids = by_domain.entry(domain.to_owned()).or_default();
        ids.extend(is_named.then_some(id));
    }
    let known = services.services();
    // Which field somebody is not told, and why.
    let (mut shares, mut left_out) = (Vec::new(), Vec::new());
    for (domain, ids) in by_domain {
        // To itself it would pass it on for ever.
        let own = known.get(&domain).filter(|_| domain != GENERAL);
        let Some(own) = own.and_then(|own| own.get(service)) else {
            if !ids.is_empty() {
                tracing::warn!(
                    target: "cave_home_hub",
                    "{GENERAL}.{service} is not possible for {}",
                    ids.join(", ")
                );
            }
            continue;
        };
        // The rooms and devices stay: the service finds what it can ask there.
        let mut share = fields.clone();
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
        let takes = own.takes.iter().any(|group| group.contains(&name));
        return (!takes).then(|| format!("{domain}.{named} does not take `{name}`"));
    }
    let check = service.schema.as_ref()?;
    match check(&json!({ ENTITY_ID: [], name: value })).err()? {
        HassError::ServiceValidationError(why) => Some(why),
        other => Some(other.to_string()),
    }
}
