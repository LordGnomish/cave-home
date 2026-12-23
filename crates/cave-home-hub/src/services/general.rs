// SPDX-License-Identifier: Apache-2.0
//! `homeassistant.turn_on`, `turn_off` and `toggle`: the service of that name
//! of whatever it is for (`async_handle_turn_service`,
//! `components/homeassistant/__init__.py`).

use super::target::{ENTITY_ID, Target};
use super::{invalid, named_values, running};
use crate::home::Inner;
use cave_home_automation::service::{ServiceResponse, service_handler};
use cave_home_automation::{HassResult, ServiceCall, ServiceRegistry, SupportsResponse};
use futures::future::join_all;
use serde_json::Value;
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
    // The ones that are named, by domain. A domain without any has some in the
    // rooms or devices.
    let mut by_domain: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, is_named) in found {
        let domain = id.split_once('.').map_or("", |(domain, _)| domain);
        let ids = by_domain.entry(domain.to_owned()).or_default();
        ids.extend(is_named.then_some(id));
    }
    if by_domain.is_empty() {
        tracing::error!(target: "cave_home_hub", "{GENERAL}.{service} is for no entity");
        return Ok(None);
    }
    let mut calls = Vec::new();
    for (domain, ids) in by_domain {
        // To itself it would pass it on for ever.
        if domain == GENERAL || !services.has_service(&domain, service) {
            if !ids.is_empty() {
                tracing::warn!(
                    target: "cave_home_hub",
                    "{GENERAL}.{service} is not possible for {}",
                    ids.join(", ")
                );
            }
            continue;
        }
        // The rooms and devices stay: the service finds what it can ask there.
        let mut data = fields.clone();
        if ids.is_empty() {
            data.remove(ENTITY_ID);
        } else {
            data.insert(ENTITY_ID.to_owned(), ids.into());
        }
        let (services, service) = (services.clone(), call.service.clone());
        let context = Some(call.context.clone());
        calls.push(async move {
            let data = Some(Value::Object(data));
            services.call(&domain, &service, data, context, false).await
        });
    }
    // All of them, and only then the error of one.
    for answer in join_all(calls).await {
        answer?;
    }
    Ok(None)
}
