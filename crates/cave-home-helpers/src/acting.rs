// SPDX-License-Identifier: Apache-2.0
//! What helpers do in the home that takes time, and the services of scenes
//! that are for no scene in particular.

use crate::calls::{Targets, split};
use crate::config::Thing;
use crate::kinds::{Act, Settings};
use crate::reach::{self, Shown};
use crate::running::{Running, Unit};
use crate::scene::{self, DOMAIN, New, Wanted};
use cave_home_automation::service::{ServiceCall, ServiceSchema, service_handler};
use cave_home_automation::{HassResult, SupportsResponse};
use cave_home_hub::{Context, HassError, Refused};
use futures::future::join_all;
use serde_json::{Value, json};
use std::sync::Arc;

/// What a scene that a service has made is told by, before its id.
const MADE: &str = "made:";

/// The services that are for no scene in particular.
pub const SERVICES: [&str; 3] = ["apply", "create", "delete"];

impl Running {
    pub async fn act(&self, act: Act, context: &Context) -> HassResult<()> {
        match act {
            Act::Reach { wanted, transition } => self.reach(&wanted, transition, context).await,
        }
    }

    /// Bring every entity in `wanted` into its state: all of them at the same
    /// time, and only then the error of one.
    async fn reach(
        &self,
        wanted: &Wanted,
        transition: Option<f64>,
        context: &Context,
    ) -> HassResult<()> {
        let entities = wanted.iter();
        let calls = entities.map(|(id, wanted)| self.reach_one(id, wanted, transition, context));
        let answers = join_all(calls).await.into_iter();
        let failed: Vec<String> = answers
            .filter_map(Result::err)
            .map(|error| error.to_string())
            .collect();
        if failed.is_empty() {
            Ok(())
        } else {
            Err(HassError::Other(failed.join("; ")))
        }
    }

    async fn reach_one(
        &self,
        id: &str,
        wanted: &Shown,
        transition: Option<f64>,
        context: &Context,
    ) -> HassResult<()> {
        let domain = id.split('.').next().unwrap_or_default();
        let calls = match self.home.states().get(id) {
            None => Err(format!(
                "a scene wants something of {id}, which is not there"
            )),
            Some(_) if !reach::DOMAINS.contains(&domain) => Err(format!(
                "a scene leaves {id} as it is: nothing can bring a {domain} into a state yet"
            )),
            Some(is) => {
                let is = Shown {
                    state: is.state,
                    attributes: is.attributes,
                };
                let calls = reach::calls(domain, &is, wanted, transition);
                calls.ok_or_else(|| {
                    let state = &wanted.state;
                    format!("a scene wants {id} to be `{state}`, and it cannot be that")
                })
            }
        };
        let calls = match calls {
            Ok(calls) => calls,
            Err(why) => {
                tracing::warn!(target: "cave_home_helpers", "{why}");
                return Ok(());
            }
        };
        for (service, mut data) in calls {
            data.insert("entity_id".to_owned(), json!(id));
            let (data, context) = (Some(Value::Object(data)), Some(context.clone()));
            let services = self.home.services();
            services.call(domain, service, data, context, false).await?;
        }
        Ok(())
    }

    /// Register the services of [`SERVICES`].
    pub fn offer_scenes(self: &Arc<Self>) {
        for service in SERVICES {
            let running = Arc::downgrade(self);
            let handler = service_handler(move |call: ServiceCall| {
                let running = running.clone();
                async move {
                    let running = running.upgrade();
                    let running = running.ok_or_else(|| HassError::msg(Refused::Stopped))?;
                    running.serve_scenes(service, &call).await?;
                    Ok(None)
                }
            });
            let invalid = move |why: String| {
                HassError::ServiceValidationError(format!("{DOMAIN}.{service} {why}"))
            };
            let check: ServiceSchema = Arc::new(move |data| {
                match service {
                    "apply" => scene::applied(data).map(drop),
                    "create" => scene::created(data).map(drop),
                    _ => split(data).map(drop),
                }
                .map_err(invalid)?;
                Ok(data.clone())
            });
            let services = self.home.services();
            services.register(
                DOMAIN,
                service,
                handler,
                Some(check),
                SupportsResponse::None,
            );
        }
    }

    async fn serve_scenes(self: &Arc<Self>, service: &str, call: &ServiceCall) -> HassResult<()> {
        match service {
            "apply" => {
                let (wanted, transition) = scene::applied(&call.data).map_err(HassError::msg)?;
                self.reach(&wanted, transition, &call.context).await
            }
            "create" => {
                let mut new = Some(scene::created(&call.data).map_err(HassError::msg)?);
                self.in_turn(|| {
                    if let Some(new) = new.take() {
                        self.create(new);
                    }
                })
                .map_err(HassError::msg)
            }
            _ => {
                let (targets, _) = split(&call.data).map_err(HassError::msg)?;
                self.in_turn(|| self.delete(&targets))
                    .map_err(HassError::msg)?
                    .map_err(HassError::Other)
            }
        }
    }

    fn create(self: &Arc<Self>, new: New) {
        let New {
            id,
            mut wanted,
            as_now,
        } = new;
        for entity_id in as_now {
            if let Some(state) = self.home.states().get(&entity_id) {
                let shown = Shown {
                    state: state.state,
                    attributes: state.attributes,
                };
                wanted.insert(entity_id, shown);
            } else {
                tracing::warn!(
                    target: "cave_home_helpers",
                    "{entity_id} is not there and is left out of the scene `{id}`"
                );
            }
        }
        if wanted.is_empty() {
            tracing::warn!(target: "cave_home_helpers", "the scene `{id}` would be empty");
            return;
        }
        let entity_id = format!("{DOMAIN}.{id}");
        if let Some(there) = self.scene(&entity_id) {
            if !there.thing.lock().is_made {
                tracing::warn!(
                    target: "cave_home_helpers",
                    "there is a scene `{id}` in your files, which stays as it is"
                );
                return;
            }
            self.remove(&there);
        }
        let thing = Thing {
            domain: DOMAIN,
            key: format!("{MADE}{id}"),
            object_id: id.clone(),
            name: Some(id),
            icon: None,
            settings: Settings::Scene(scene::Settings { id: None, wanted }),
            is_made: true,
        };
        self.add(thing.id(), thing);
    }

    fn delete(&self, targets: &Targets) -> Result<(), String> {
        let ids = match targets {
            Targets::Named { entities, .. } => entities.clone(),
            Targets::All => {
                let units = self.all().into_iter();
                let made = units.filter(|unit| unit.thing.lock().is_made);
                made.map(|unit| unit.entity_id.clone()).collect()
            }
        };
        for id in ids {
            let scene = self.scene(&id);
            let scene = scene.ok_or_else(|| format!("{id} is no scene of your home"))?;
            if !scene.thing.lock().is_made {
                return Err(format!(
                    "{id} is in your files, and can only be taken out there"
                ));
            }
            self.remove(&scene);
        }
        Ok(())
    }

    fn scene(&self, entity_id: &str) -> Option<Arc<Unit>> {
        let is_it = |unit: &Arc<Unit>| unit.entity_id == entity_id && unit.is_of(DOMAIN);
        self.all().into_iter().find(is_it)
    }

    /// Remove the scenes that services had made before the power failed. In
    /// Home Assistant they are gone after a start as well.
    pub fn forget_made(&self) {
        for entry in self.home.entities().list() {
            let is_made = entry.platform == DOMAIN && entry.unique_id.starts_with(MADE);
            if is_made && self.scene(&entry.entity_id).is_none() {
                // The only error is that it is gone.
                let _ = self.home.remove_entity(&entry.entity_id);
            }
        }
    }

    /// Remove all of them.
    pub fn remove_made(&self) {
        for unit in self.all() {
            if unit.thing.lock().is_made {
                self.remove(&unit);
            }
        }
    }
}
