// SPDX-License-Identifier: Apache-2.0
//! Services that another crate brings to the home: those of a helper,
//! `timer.start` say, or those of an adapter, `wled.preset`.
//!
//! A service of the home is for entities, rooms and devices, however it is
//! called. The home finds out whom a call is for and says who is missing; the
//! crate says what the service takes, and does it for one entity after the
//! other. The rest is as for the services of the home itself:
//!
//! - An entity that is named and does not exist, is not available or is none of
//!   those the service is for is left out, with a line in the log that says
//!   which.
//! - One that is named and cannot do it is an error, and one that is only found
//!   through a room or a device is left out without a word.
//! - A field the service does not take, or cannot use, is an error before
//!   anybody is asked, and is said at the start of the home if it is in a rule.
//! - The entities are asked at the same time, and the call returns when all of
//!   them have been.
//!
//! A helper offers its service for a domain:
//!
//! ```
//! # use std::sync::Arc;
//! # use std::time::Duration;
//! use cave_home_hub::service::{EntityService, Field, ServiceHandle, Whom};
//! use cave_home_hub::{Home, Refused};
//!
//! # struct Timers;
//! # impl Timers {
//! #     fn start(&self, _id: &str, _time: Option<Duration>, _why: cave_home_hub::Context) {}
//! # }
//! fn offer(home: &Home, timers: Arc<Timers>) -> Result<ServiceHandle, Refused> {
//!     let start = EntityService::new("timer", "start", Whom::Domain("timer"), |fields| {
//!         fields.get("duration").map(Field::duration).transpose()
//!     });
//!     home.add_service(start.takes(&["duration"]), move |asked, duration| {
//!         timers.start(&asked.entity.id, duration, asked.context);
//!         std::future::ready(Ok(None))
//!     })
//! }
//! ```
//!
//! and an adapter for the entities it has added:
//!
//! ```
//! # use std::collections::HashMap;
//! # use std::sync::Arc;
//! # use cave_home_hub::ControlError;
//! # use cave_home_hub::service::{EntityService, ServiceHandle, Whom};
//! # use cave_home_hub::{Home, Refused};
//! # struct Lamp;
//! # impl Lamp { async fn show(&self, _preset: i64) -> Result<(), ControlError> { Ok(()) } }
//! fn offer(
//!     home: &Home,
//!     lamps: Arc<HashMap<String, Lamp>>,
//! ) -> Result<ServiceHandle, Refused> {
//!     let lights = Whom::Platform { platform: "wled", domain: "light" };
//!     let preset = EntityService::new("wled", "preset", lights, |fields| {
//!         fields.need("preset")?.whole_in(1..=250)
//!     });
//!     home.add_service(preset.takes(&["preset"]), move |asked, preset| {
//!         let lamps = lamps.clone();
//!         async move {
//!             let lamp = lamps.get(&asked.entity.unique_id);
//!             lamp.ok_or(ControlError::NotSupported)?.show(preset).await?;
//!             Ok(None)
//!         }
//!     })
//! }
//! ```

mod entity;
mod fields;

pub use entity::Entity;
pub use fields::{Field, Fields};

use crate::home::Inner;
use crate::services::{self, Answer, Offer};
use crate::{ControlError, Home, Refused, RegistryEntry};
use cave_home_automation::service::{ServiceFuture, ServiceResponse};
use cave_home_automation::{Context, ServiceCall, SupportsResponse};
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Weak};

/// Which entities a service is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whom {
    /// All of this domain, whoever has added them.
    Domain(&'static str),
    /// Those of this domain that this adapter has added.
    Platform {
        platform: &'static str,
        domain: &'static str,
    },
}

impl Whom {
    /// The domain that all of these have.
    pub(crate) const fn domain(self) -> &'static str {
        match self {
            Self::Domain(domain) | Self::Platform { domain, .. } => domain,
        }
    }

    /// Whether the entity `known` is one of these.
    pub(crate) fn has(self, known: &RegistryEntry) -> bool {
        match self {
            Self::Domain(domain) => known.domain == domain,
            Self::Platform { platform, domain } => {
                known.domain == domain && known.platform == platform
            }
        }
    }
}

/// A service for entities, that takes `T` besides whom it is for. A home offers
/// it with [`Home::add_service`].
///
/// Two things to know before offering one:
///
/// - It is offered **once for all devices** of an adapter, and not once for each
///   of them: the last one under a name takes the place of those before it. Whom
///   a call is for is in [`Asked`], one entity at a time.
/// - What does it **must not own the [`ServiceHandle`]**. The home owns what does
///   it for as long as the service is there, and that is as long as the handle
///   is: neither would ever go. An adapter keeps the handle next to the devices
///   that it shares with its service, and not among them.
///
/// A service that is for no entity, `knx.send` say or an action that somebody
/// has written for a device of their own, is none of these. It is registered
/// with `home.services().register(...)`, gets the call as it stands, checks it
/// by itself, and is taken back with `home.services().remove(...)`.
#[derive(Debug)]
pub struct EntityService<T> {
    domain: &'static str,
    name: &'static str,
    whom: Whom,
    takes: &'static [&'static str],
    needs: &'static [u32],
    answers: SupportsResponse,
    read: fn(Fields<'_>) -> Result<T, String>,
}

impl<T> Clone for EntityService<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for EntityService<T> {}

impl<T> EntityService<T> {
    /// The service `domain.name` for `whom`.
    ///
    /// `read` makes what the entities are asked for out of what a call says,
    /// or says why it cannot, in words that follow the name of the service:
    /// ``needs a `preset` ``. The functions of [`Field`] do. It is also asked
    /// for a call that nobody makes, to find a mistake in a rule before the
    /// rule runs.
    ///
    /// The `turn_on`, `turn_off` or `toggle` of a domain is called by the general
    /// services as well, with those of their fields that it takes. To find out
    /// which these are, they ask with one field at a time: one that `read` refuses
    /// without another is not passed on.
    pub const fn new(
        domain: &'static str,
        name: &'static str,
        whom: Whom,
        read: fn(Fields<'_>) -> Result<T, String>,
    ) -> Self {
        Self {
            domain,
            name,
            whom,
            takes: &[],
            needs: &[],
            answers: SupportsResponse::None,
            read,
        }
    }

    /// The fields it takes besides `entity_id`, `area_id`, `device_id` and
    /// `exclude`. A call with any other one is refused.
    #[must_use]
    pub const fn takes(mut self, fields: &'static [&'static str]) -> Self {
        self.takes = fields;
        self
    }

    /// What an entity has to have said that it can do, in
    /// `supported_features`: all of one of `features`. Without this, every
    /// entity can do it.
    #[must_use]
    pub const fn needs(mut self, features: &'static [u32]) -> Self {
        self.needs = features;
        self
    }

    /// Whether whoever calls it gets an answer. It has that of each entity,
    /// under its entity id.
    #[must_use]
    pub const fn answers(mut self, answers: SupportsResponse) -> Self {
        self.answers = answers;
        self
    }
}

/// One entity that a call is for.
#[derive(Debug, Clone)]
pub struct Asked {
    pub entity: Entity,
    /// Whether the call names it. Otherwise it was found through a room, a
    /// device or `all`.
    pub is_named: bool,
    /// Who has called, and why: for the events that come of it.
    pub context: Context,
    /// Whether somebody waits for an answer.
    pub wants_answer: bool,
}

/// A service that a home offers. It goes when this is dropped, unless somebody
/// has registered another one under its name since.
#[must_use = "the service goes with it"]
pub struct ServiceHandle {
    home: Weak<Inner>,
    domain: &'static str,
    name: &'static str,
    /// What tells it from another one with the same name.
    handler: Weak<dyn Fn(ServiceCall) -> ServiceFuture + Send + Sync>,
}

impl fmt::Debug for ServiceHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ServiceHandle({}.{})", self.domain, self.name)
    }
}

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        let Some(home) = self.home.upgrade() else {
            return;
        };
        // Nobody can register another one in between: only whoever has the turn
        // can, and in a home that has stopped nobody gets it.
        let _turn = home.turn();
        let services = home.services.services();
        // As the registry has them.
        let named = services.get(&self.domain.to_ascii_lowercase());
        let named = named.and_then(|own| own.get(&self.name.to_ascii_lowercase()));
        let is_still_there = named
            .is_some_and(|service| Weak::ptr_eq(&Arc::downgrade(&service.handler), &self.handler));
        drop(services);
        if is_still_there {
            // What it does is code of whoever has offered it.
            let handler = self.handler.upgrade();
            home.services.remove(self.domain, self.name);
            home.let_go(handler);
        }
    }
}

impl Home {
    /// Offer `service`, for as long as the returned handle lives. `ask` does it
    /// for one entity, and answers `None` or what the service has to say. See
    /// [`service`](crate::service) for examples.
    ///
    /// Offer it once for all devices, because one that is offered under the name
    /// of another takes its place. `ask` must not own the handle, because the
    /// service would then never go. For a service without entities there is
    /// [`Home::services`].
    ///
    /// The future of `ask` may be dropped where it is: when the home stops while
    /// an automation calls, or when somebody else who calls does not wait any
    /// longer.
    ///
    /// # Errors
    /// [`Refused::Stopped`], or [`Refused::OwnService`] for the name of a
    /// service of the home itself.
    pub fn add_service<T, F>(
        &self,
        service: EntityService<T>,
        ask: impl Fn(Asked, T) -> F + Send + Sync + 'static,
    ) -> Result<ServiceHandle, Refused>
    where
        T: Clone + Send + Sync + 'static,
        F: Future<Output = Result<ServiceResponse, ControlError>> + Send + 'static,
    {
        let (domain, name) = (service.domain, service.name);
        // In large letters or not: the registry does not tell them apart.
        let (named, own) = (domain.to_ascii_lowercase(), name.to_ascii_lowercase());
        if services::is_own(&named, &own) {
            return Err(Refused::OwnService(format!("{named}.{own}")));
        }
        let ask = Arc::new(ask);
        let read = service.read;
        let offer = Offer {
            domain,
            name,
            whom: service.whom,
            takes: service.takes.to_vec(),
            needs: service.needs,
            features: |_| 0,
            answers: service.answers,
            read: Box::new(move |fields| {
                let wanted = read(fields)?;
                let ask = ask.clone();
                Ok(Box::new(move |asked, _| -> Option<Answer> {
                    let (ask, wanted) = (ask.clone(), wanted.clone());
                    // Nothing of it runs before the home is done with looking.
                    Some(Box::pin(async move { ask(asked, wanted).await }))
                }))
            }),
        };
        let _turn = self.inner.turn()?;
        let home = Arc::downgrade(&self.inner);
        let handler = services::offer(&self.inner.services, &home, offer);
        Ok(ServiceHandle {
            home,
            domain,
            name,
            handler: Arc::downgrade(&handler),
        })
    }
}
