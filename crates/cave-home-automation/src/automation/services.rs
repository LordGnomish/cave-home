// SPDX-License-Identifier: Apache-2.0
//! The services for the entities that stand for automations.
//!
//! A rule that `automation.turn_off` has turned off is on again after the next
//! start of the home, as its text says (`initial_state`). Home Assistant
//! remembers it (`RestoreEntity`); nothing here writes it down.
//!
//! # Upstream: `homeassistant/components/automation/__init__.py::async_setup`

use std::sync::{Arc, Weak};

use minijinja::value::Value;
use serde_json::{Map, Value as Json, json};

use super::engine::Shared;
use super::rule::Rule;
use crate::error::{HassError, HassResult};
use crate::service::{ServiceCall, ServiceResponse, SupportsResponse, service_handler};
use crate::template::Variables;

const DOMAIN: &str = "automation";

/// The services, and what each of them takes besides `entity_id`.
const SERVICES: [(&str, &[&str]); 4] = [
    ("turn_on", &[]),
    ("turn_off", &["stop_actions"]),
    ("toggle", &[]),
    ("trigger", &["skip_condition", "variables"]),
];

pub fn register(shared: &Arc<Shared>) {
    for (service, takes) in SERVICES {
        let home = Arc::downgrade(shared);
        shared.services.register(
            DOMAIN,
            service,
            service_handler(move |call| carry_out(home.clone(), call)),
            Some(Arc::new(move |data| {
                checked(takes, data).map_err(|why| {
                    HassError::ServiceValidationError(format!("{DOMAIN}.{service} {why}"))
                })
            })),
            SupportsResponse::None,
        );
    }
}

/// `data` with a list as its `entity_id`.
fn checked(takes: &[&str], data: &Json) -> Result<Json, String> {
    let mut fields = match data {
        Json::Object(fields) => fields.clone(),
        Json::Null => Map::new(),
        _ => return Err("takes names with values".to_owned()),
    };
    let is_other = |name: &&String| name.as_str() != "entity_id" && !takes.contains(&name.as_str());
    if let Some(other) = fields.keys().find(is_other) {
        return Err(format!("does not take `{other}`"));
    }
    for name in ["stop_actions", "skip_condition"] {
        if fields
            .get(name)
            .is_some_and(|value| yes_or_no(value).is_none())
        {
            return Err(format!("takes `true` or `false` for `{name}`"));
        }
    }
    if fields
        .get("variables")
        .is_some_and(|value| !value.is_object())
    {
        return Err("takes names with values for `variables`".to_owned());
    }
    let ids = match fields.get("entity_id") {
        Some(Json::String(ids)) => ids
            .split(',')
            .map(|id| json!(id.trim().to_lowercase()))
            .collect(),
        Some(Json::Array(ids)) => ids
            .iter()
            .map(|id| id.as_str().map(|id| json!(id.trim().to_lowercase())))
            .collect::<Option<Vec<_>>>()
            .ok_or("needs the id of an automation as `entity_id`")?,
        _ => return Err("needs an `entity_id`".to_owned()),
    };
    fields.insert("entity_id".to_owned(), Json::Array(ids));
    Ok(Json::Object(fields))
}

fn yes_or_no(value: &Json) -> Option<bool> {
    crate::template::boolean(&Value::from_serialize(value))
}

impl Shared {
    /// The automations that a call is for. The log names those that are not
    /// there.
    fn named(&self, call: &ServiceCall) -> Vec<Arc<Rule>> {
        let ids: Vec<&str> = call.data["entity_id"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
            .collect();
        let entities = self.entities.lock().clone();
        if ids == ["all"] {
            return entities.values().cloned().collect();
        }
        let find = |id: &&str| {
            let rule = entities.get(*id).cloned();
            if rule.is_none() && *id != "none" {
                tracing::warn!(
                    target: "cave_home_automation::engine",
                    "{DOMAIN}.{}: there is no `{id}`",
                    call.service
                );
            }
            rule
        };
        ids.iter().filter_map(find).collect()
    }
}

async fn carry_out(home: Weak<Shared>, call: ServiceCall) -> HassResult<ServiceResponse> {
    let shared = home.upgrade();
    let shared = shared.ok_or_else(|| HassError::msg("nothing starts any more in this home"))?;
    let rules = shared.named(&call);
    let is = |name: &str, other: bool| yes_or_no(&call.data[name]).unwrap_or(other);
    if call.service != "trigger" {
        shared.bus.in_turn(&mut || {
            for rule in &rules {
                let turns_on = match call.service.as_str() {
                    "turn_on" => true,
                    "turn_off" => false,
                    _ => !rule.automation().enabled,
                };
                if turns_on {
                    rule.turn_on();
                } else {
                    rule.turn_off(!is("stop_actions", true));
                }
            }
        });
        return Ok(None);
    }
    let given = call.data["variables"].as_object().into_iter().flatten();
    let given: Variables = given
        .map(|(name, value)| (name.clone(), Value::from_serialize(value)))
        .collect();
    let skips = is("skip_condition", true);
    let runs = rules.iter().map(|rule| {
        let context = Some(call.context.clone());
        shared.run_by_hand(rule, context, given.clone(), skips)
    });
    for done in futures::future::join_all(runs).await {
        if let Err(error) = done {
            // The rule has said so itself if a step has failed.
            tracing::warn!(
                target: "cave_home_automation::engine",
                %error,
                "an automation that somebody has started did not come to its end — look at its \
                 steps"
            );
        }
    }
    Ok(None)
}
