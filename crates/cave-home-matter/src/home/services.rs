// SPDX-License-Identifier: Apache-2.0
//! The services for what the home does not know yet: locks and thermostats.
//!
//! They take what the services of the same names of Home Assistant take
//! (`components/{lock,climate}/__init__.py`, release 2026.5.2), as
//! far as a Matter device understands it. Something a service does not take is
//! an error, and nobody has been asked then.

use super::things::PLATFORM;
use super::wish::Wish;
use super::{Inner, LOG};
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_automation::state::valid_entity_id;
use cave_home_hub::{HassError, ServiceRegistry};
use futures::future::join_all;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, Weak};

const ENTITY_ID: &str = "entity_id";

const ALL: [&str; 5] = ["lock", "unlock", "open", "set_temperature", "set_hvac_mode"];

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
    pub fn register(inner: &Arc<Inner>) -> Self {
        let registry = inner.home.services().clone();
        for service in ALL {
            // The home holds its services, and the adapter the home.
            let inner = Arc::downgrade(inner);
            registry.register(
                PLATFORM,
                service,
                service_handler(move |call| {
                    let inner = inner.clone();
                    async move {
                        let (ids, wish) = read(service, &call.data)?;
                        ask(&inner, ids, wish).await.map(|()| None)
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

/// Ask everything in `ids` for `wish`, all of them at the same time.
async fn ask(inner: &Weak<Inner>, ids: BTreeSet<String>, wish: Wish) -> Result<(), HassError> {
    let stopped = || HassError::Other("your home does not listen to its Matter devices".into());
    let inner = inner.upgrade().ok_or_else(stopped)?;
    let answers = join_all(ids.iter().map(|id| {
        let (inner, wish) = (&inner, wish.clone());
        async move {
            let answer = inner.ask(id, wish).await;
            answer.map_err(|error| format!("{id}: {error}"))
        }
    }))
    .await;
    let failed: Vec<String> = answers.into_iter().filter_map(Result::err).collect();
    if failed.is_empty() {
        return Ok(());
    }
    let failed = failed.join("; ");
    tracing::debug!(target: LOG, "{failed}");
    Err(HassError::Other(failed))
}

/// The data of a call, from which each thing is taken once.
struct Data<'a> {
    service: &'a str,
    rest: Map<String, Value>,
}

impl Data<'_> {
    fn invalid(&self, why: &str) -> HassError {
        let service = self.service;
        HassError::ServiceValidationError(format!("{PLATFORM}.{service} {why}"))
    }

    /// The number called `name`, which is to be from `least` to `most`.
    fn number(&mut self, name: &str, least: f64, most: f64) -> Result<Option<f64>, HassError> {
        let Some(value) = self.rest.remove(name) else {
            return Ok(None);
        };
        let number = value.as_f64().or_else(|| value.as_str()?.parse().ok());
        number
            .filter(|number| (least..=most).contains(number))
            .map(Some)
            .ok_or_else(|| self.invalid(&format!("takes {least} to {most} for `{name}`")))
    }

    fn needed<T>(&self, name: &str, value: Option<T>) -> Result<T, HassError> {
        value.ok_or_else(|| self.invalid(&format!("needs a `{name}`")))
    }
}

/// Whom a call is for, and what it wants.
fn read(service: &str, data: &Value) -> Result<(BTreeSet<String>, Wish), HassError> {
    let mut data = Data {
        service,
        rest: data.as_object().cloned().unwrap_or_default(),
    };
    let ids = match data.rest.remove(ENTITY_ID) {
        Some(Value::String(ids)) => ids
            .split(',')
            .map(|id| Some(id.trim().to_lowercase()))
            .collect(),
        Some(Value::Array(ids)) => {
            let ids = ids.iter().map(|id| id.as_str().map(str::to_lowercase));
            ids.collect::<Option<BTreeSet<_>>>()
        }
        _ => None,
    };
    let ids = ids.filter(|ids| !ids.is_empty() && ids.iter().all(|id| valid_entity_id(id)));
    let ids = data.needed(ENTITY_ID, ids)?;
    let wish = match service {
        "lock" => Wish::Lock,
        "unlock" => Wish::Unlock,
        "open" => Wish::OpenDoor,
        "set_temperature" => {
            let degrees = data.number("temperature", -50.0, 100.0)?;
            Wish::Temperature(data.needed("temperature", degrees)?)
        }
        _ => {
            let mode = data.rest.remove("hvac_mode");
            let mode = mode.and_then(|mode| mode.as_str().map(str::to_owned));
            Wish::Mode(data.needed("hvac_mode", mode)?)
        }
    };
    if let Some(name) = data.rest.keys().next() {
        return Err(data.invalid(&format!("does not take `{name}`")));
    }
    Ok((ids, wish))
}
