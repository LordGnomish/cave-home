// SPDX-License-Identifier: Apache-2.0
//! What the home can ask of a door and of the recording of a camera.
//!
//! A [`Control`](cave_home_hub::Control) knows only on and off, and the home
//! has no services for `lock` and `select` yet. So the adapter registers those
//! it needs, unless somebody else has: `lock.unlock` and `lock.open`, which
//! both open a door for a moment, and `select.select_option`. They behave as in
//! Home Assistant 2026.5.2 (`components/lock`, `components/select`,
//! `helpers/service.py`): what is missing is left out and named in the log, and
//! the error of one does not keep the others from being asked. A door that
//! cannot be reached is an error, so that whoever stands there is told.

use super::access::AccessWire;
use super::hands::Hands;
use super::protect::{ProtectWire, RECORDING_MODES};
use super::refusal;
use cave_home_automation::service::{ServiceResponse, service_handler};
use cave_home_automation::{HassError, HassResult, ServiceCall, SupportsResponse};
use cave_home_hub::Home;
use futures_util::future::join_all;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

const LOCK: &str = "lock";
const SELECT: &str = "select";
const SERVICES: [(&str, &str); 3] = [(LOCK, "unlock"), (LOCK, "open"), (SELECT, "select_option")];

/// What a service can reach.
#[derive(Clone)]
pub enum Way {
    /// A door, by its id at the console.
    Door(Arc<AccessWire>, String),
    /// When a camera records, by the id of the camera.
    Recording(Arc<ProtectWire>, String),
}

/// By entity id.
pub type Ways = Arc<Mutex<BTreeMap<String, Way>>>;

/// The services that this adapter has registered.
pub struct Services {
    home: Home,
    registered: Vec<(&'static str, &'static str)>,
}

impl Services {
    pub fn register(home: &Home, ways: &Ways, hands: &Hands) -> Self {
        let registry = home.services();
        let registered: Vec<_> = SERVICES
            .into_iter()
            .filter(|(domain, service)| !registry.has_service(domain, service))
            .collect();
        for (domain, service) in &registered {
            // The home itself is not in there: it holds this.
            let (ways, hands) = (ways.clone(), hands.clone());
            registry.register(
                domain,
                service,
                service_handler(move |call| ask(ways.clone(), hands.clone(), call)),
                None,
                SupportsResponse::None,
            );
        }
        Self {
            home: home.clone(),
            registered,
        }
    }

    pub fn remove(&self) {
        for (domain, service) in &self.registered {
            self.home.services().remove(domain, service);
        }
    }
}

/// The entity ids in the data of a call. `None` is all of the domain.
fn entity_ids(call: &ServiceCall) -> HassResult<Option<Vec<String>>> {
    let invalid = |why: &str| {
        let (domain, service) = (&call.domain, &call.service);
        HassError::ServiceValidationError(format!("{domain}.{service} {why}"))
    };
    let named: Vec<&str> = match &call.data["entity_id"] {
        Value::String(text) => text.split(',').map(str::trim).collect(),
        Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
        _ => return Err(invalid("needs an `entity_id`")),
    };
    if named == ["all"] {
        return Ok(None);
    }
    Ok(Some(named.into_iter().map(str::to_lowercase).collect()))
}

async fn ask(ways: Ways, hands: Hands, call: ServiceCall) -> HassResult<ServiceResponse> {
    let named = entity_ids(&call)?;
    let mode = if call.domain == SELECT {
        let mode = call.data["option"].as_str().unwrap_or_default();
        if !RECORDING_MODES.contains(&mode) {
            return Err(HassError::ServiceValidationError(format!(
                "`{mode}` is no way for a camera to record; there are {}",
                RECORDING_MODES.join(", ")
            )));
        }
        Some(mode.to_owned())
    } else {
        None
    };
    let known = ways.lock().clone();
    let domain = format!("{}.", call.domain);
    let ids = named.unwrap_or_else(|| {
        let ours = known.keys().filter(|id| id.starts_with(&domain));
        ours.cloned().collect()
    });
    let (found, missing): (Vec<_>, Vec<_>) = ids
        .into_iter()
        .map(|id| {
            let way = known.get(&id).filter(|_| id.starts_with(&domain)).cloned();
            (id, way)
        })
        .partition(|(_, way)| way.is_some());
    if !missing.is_empty() {
        let missing: Vec<String> = missing.into_iter().map(|(id, _)| id).collect();
        tracing::warn!(
            target: "cave_home_unifi",
            "{}.{}: {} missing or not available",
            call.domain,
            call.service,
            missing.join(", ")
        );
    }
    let answers = found.into_iter().filter_map(|(id, way)| Some((id, way?)));
    let answers = answers.map(|(id, way)| {
        let (hands, mode) = (hands.clone(), mode.clone());
        async move {
            let answer = hands
                .work(async move {
                    match (way, mode) {
                        (Way::Door(wire, door), _) => wire.unlock(&door).await,
                        (Way::Recording(wire, camera), Some(mode)) => {
                            wire.record(&camera, &mode).await
                        }
                        (Way::Recording(..), None) => Ok(()),
                    }
                })
                .await;
            answer.map_err(|error| format!("{id}: {}", refusal(&error)))
        }
    });
    let failed: Vec<String> = join_all(answers)
        .await
        .into_iter()
        .filter_map(Result::err)
        .collect();
    if failed.is_empty() {
        Ok(None)
    } else {
        Err(HassError::Other(failed.join("; ")))
    }
}
