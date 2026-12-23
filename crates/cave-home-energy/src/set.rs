// SPDX-License-Identifier: Apache-2.0
//! The services with which a number is set and one of several words is chosen.
//!
//! The home itself has none for `number` and `select` yet. So each adapter
//! has its own for as long as it runs, `evcc.set_value` and
//! `evcc.select_option` say, and shares them with others of its kind. They take what `number.set_value` and
//! `select.select_option` of Home Assistant take
//! (`components/{number,select}/__init__.py`, release 2026.5.2), and an
//! `entity_id` in the ways the home has: one, several with commas between
//! them, or a list. An entity that is not there is left out and named in the
//! log. A value outside the limits is an error before anybody is asked, and
//! several devices are asked at the same time.

use crate::http::NoAnswer;
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_automation::state::valid_entity_id;
use cave_home_hub::{BoxFuture, HassError, ServiceRegistry};
use futures::future::join_all;
use parking_lot::Mutex;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Weak};
use thiserror::Error;

const SET_VALUE: &str = "set_value";
const SELECT_OPTION: &str = "select_option";

/// What somebody wants something to be.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    Number(f64),
    Option(String),
}

/// Why it is not. The sentences are for the household.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NotDone {
    #[error("it does not answer — check that it has power")]
    NoAnswer,
    #[error("it did not take this value")]
    NotTaken,
    #[error("it wants another password")]
    Locked,
    #[error("your home does not listen to it any more")]
    Ended,
}

impl From<NoAnswer> for NotDone {
    fn from(why: NoAnswer) -> Self {
        match why {
            NoAnswer::Silence => Self::NoAnswer,
            NoAnswer::Locked => Self::Locked,
            NoAnswer::Strange | NoAnswer::Refused => Self::NotTaken,
        }
    }
}

/// What can be asked for.
#[derive(Debug, Clone, PartialEq)]
pub enum Allowed {
    /// A number from the first to the second.
    Between(f64, f64),
    /// The same, and nothing behind the point.
    Whole(f64, f64),
    /// One of these words.
    OneOf(Vec<String>),
}

impl Allowed {
    fn check(&self, wish: &Wish) -> Result<(), String> {
        match (self, wish) {
            (Self::Whole(..), Wish::Number(value)) if value.fract().abs() > 0.0 => Err(format!(
                "takes a number without a fraction, and not {value}"
            )),
            (Self::Between(least, most) | Self::Whole(least, most), Wish::Number(value)) => {
                if (least..=most).contains(&value) {
                    Ok(())
                } else {
                    Err(format!("takes {least} to {most}, and not {value}"))
                }
            }
            (Self::OneOf(options), Wish::Option(option)) => {
                if options.contains(option) {
                    Ok(())
                } else {
                    let options = options.join("`, `");
                    Err(format!("has no `{option}`; there is `{options}`"))
                }
            }
            _ => Err("cannot be set this way".to_owned()),
        }
    }
}

/// The way to something that can be set.
pub trait Settable: Send + Sync {
    /// Ask the device for `wish`, and wait for its answer.
    fn set(&self, wish: Wish) -> BoxFuture<'_, Result<(), NotDone>>;
}

type Table = Mutex<BTreeMap<String, (Allowed, Arc<dyn Settable>)>>;

/// The two services of one kind of adapter in one home, which all of that kind
/// share.
struct Shared {
    registry: Weak<ServiceRegistry>,
    platform: &'static str,
    table: Arc<Table>,
    /// How many adapters have them.
    users: usize,
}

impl Shared {
    fn is_for(&self, registry: &Arc<ServiceRegistry>, platform: &str) -> bool {
        self.platform == platform && std::ptr::eq(self.registry.as_ptr(), Arc::as_ptr(registry))
    }
}

/// The services there are in this process. Whoever registers or removes some
/// holds this, so that nobody removes what somebody else has just registered.
static ALL: Mutex<Vec<Shared>> = Mutex::new(Vec::new());

/// The two services of one adapter, for as long as this lives.
pub struct Settings {
    registry: Arc<ServiceRegistry>,
    platform: &'static str,
    places: Places,
}

impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Settings").field(&self.platform).finish()
    }
}

impl Drop for Settings {
    fn drop(&mut self) {
        for entity_id in self.places.mine.lock().iter() {
            self.places.table.lock().remove(entity_id);
        }
        self.leave(&mut ALL.lock());
    }
}

impl Settings {
    /// Remove the services if nobody else in `all` has them.
    fn leave(&self, all: &mut Vec<Shared>) {
        let mut places = all.iter();
        let place = places.position(|shared| shared.is_for(&self.registry, self.platform));
        let Some(place) = place else {
            return;
        };
        all[place].users -= 1;
        if all[place].users == 0 {
            all.swap_remove(place);
            for service in [SET_VALUE, SELECT_OPTION] {
                self.registry.remove(self.platform, service);
            }
        }
    }
}

/// What an adapter puts its entities in.
#[derive(Clone)]
pub struct Places {
    table: Arc<Table>,
    /// Those of this adapter.
    mine: Arc<Mutex<BTreeSet<String>>>,
}

impl fmt::Debug for Places {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.mine.lock().iter()).finish()
    }
}

impl Places {
    /// Have `entity_id` set by `way`, within what is `allowed`.
    pub fn put(&self, entity_id: &str, allowed: Allowed, way: Arc<dyn Settable>) {
        self.mine.lock().insert(entity_id.to_owned());
        let mut table = self.table.lock();
        table.insert(entity_id.to_owned(), (allowed, way));
    }

    /// `entity_id` cannot be set any more.
    pub fn remove(&self, entity_id: &str) {
        self.mine.lock().remove(entity_id);
        self.table.lock().remove(entity_id);
    }
}

impl Settings {
    /// Register `platform.set_value` and `platform.select_option`, or share
    /// them with the other adapters of that kind.
    #[must_use]
    pub fn register(registry: Arc<ServiceRegistry>, platform: &'static str) -> Self {
        let mut all = ALL.lock();
        let there = all
            .iter_mut()
            .find(|shared| shared.is_for(&registry, platform));
        let table = if let Some(shared) = there {
            shared.users += 1;
            shared.table.clone()
        } else {
            let table = Arc::<Table>::default();
            register(&registry, platform, &table);
            all.push(Shared {
                registry: Arc::downgrade(&registry),
                platform,
                table: table.clone(),
                users: 1,
            });
            table
        };
        drop(all);
        Self {
            registry,
            platform,
            places: Places {
                table,
                mine: Arc::default(),
            },
        }
    }

    #[must_use]
    pub fn places(&self) -> Places {
        self.places.clone()
    }
}

fn register(registry: &ServiceRegistry, platform: &'static str, table: &Arc<Table>) {
    for service in [SET_VALUE, SELECT_OPTION] {
        let table = table.clone();
        registry.register(
            platform,
            service,
            service_handler(move |call| {
                let table = table.clone();
                async move {
                    let (ids, wish) = read(platform, service, &call.data)?;
                    ask(&table, platform, service, ids, wish).await?;
                    Ok(None)
                }
            }),
            Some(Arc::new(move |data| {
                read(platform, service, data).map(|_| data.clone())
            })),
            SupportsResponse::None,
        );
    }
}

async fn ask(
    table: &Table,
    platform: &str,
    service: &str,
    ids: BTreeSet<String>,
    wish: Wish,
) -> Result<(), HassError> {
    let (mut ways, mut missing) = (Vec::new(), Vec::new());
    for id in ids {
        let place = table.lock().get(&id).cloned();
        match place {
            Some((allowed, way)) => {
                allowed.check(&wish).map_err(|why| {
                    HassError::ServiceValidationError(format!("{platform}.{service}: {id} {why}"))
                })?;
                ways.push((id, way));
            }
            None => missing.push(id),
        }
    }
    if !missing.is_empty() {
        tracing::warn!(
            target: "cave_home_energy",
            "{platform}.{service}: {} missing or not available",
            missing.join(", ")
        );
    }
    let answers = join_all(ways.into_iter().map(|(id, way)| {
        let wish = wish.clone();
        async move { way.set(wish).await.map_err(|why| format!("{id}: {why}")) }
    }))
    .await;
    let failed: Vec<String> = answers.into_iter().filter_map(Result::err).collect();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(HassError::Other(failed.join("; ")))
    }
}

/// Whom a call is for, and what it wants.
fn read(
    platform: &str,
    service: &str,
    data: &Value,
) -> Result<(BTreeSet<String>, Wish), HassError> {
    let read = || {
        let none = Map::new();
        let fields = data.as_object().unwrap_or(&none);
        let field = if service == SET_VALUE {
            "value"
        } else {
            "option"
        };
        let mut names = fields.keys();
        if let Some(name) = names.find(|name| *name != "entity_id" && *name != field) {
            return Err(format!("does not take `{name}`"));
        }
        let ids = entity_ids(fields.get("entity_id"))?;
        let given = fields.get(field);
        let given = given.ok_or_else(|| format!("needs `{field}`"))?;
        let wish = if service == SET_VALUE {
            // A file may have it in quotes.
            let value = match given {
                Value::String(text) => text.trim().parse().ok(),
                value => value.as_f64(),
            };
            let value = value.filter(|value: &f64| value.is_finite());
            Wish::Number(value.ok_or_else(|| "takes a number for `value`".to_owned())?)
        } else {
            let option = given.as_str();
            Wish::Option(
                option
                    .ok_or_else(|| "takes a word for `option`".to_owned())?
                    .to_owned(),
            )
        };
        Ok((ids, wish))
    };
    read().map_err(|why| HassError::ServiceValidationError(format!("{platform}.{service} {why}")))
}

fn entity_ids(given: Option<&Value>) -> Result<BTreeSet<String>, String> {
    let given = given.ok_or_else(|| "needs an `entity_id`".to_owned())?;
    let wrong = |id: &Value| format!("cannot be for {id}, which is no entity id");
    let named: Vec<&str> = match given {
        Value::String(text) => text.split(',').collect(),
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
    ids.collect()
}
