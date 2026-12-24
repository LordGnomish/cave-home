// SPDX-License-Identifier: Apache-2.0
//! The services of the home: what the devices of each kind can be asked for,
//! and the general ones of `homeassistant`.
//!
//! A service asks devices and never sets a state: the state changes when a
//! device reports it. For the rest they behave as in Home Assistant
//! (`helpers/service.py`, `helpers/target.py`, `helpers/config_validation.py`, and
//! `services.py` and `entity.py` of the components):
//!
//! - A call is for entities, rooms or devices ([`target`]). `entity_id` is one
//!   id, several with commas between them, or a list, in small letters or not;
//!   `all` alone is every entity of the domain, `none` is nobody. `area_id` and
//!   `device_id` are one id or a list. What stands in `exclude` in the same way is
//!   not asked, however the call has found it.
//! - Of the entities that are named, those that do not exist, belong to
//!   another domain or are not available are left out. The log names them, and
//!   says which of them are only of another kind, and the call goes on for the
//!   others. One that cannot do what the call is about is an error, and nobody
//!   is asked then.
//! - Of those that are found through a room or a device, whatever cannot do it
//!   is left out without a word: whoever opens the covers of a room does not
//!   mean its lamps. That a device itself says so when it is asked is the same.
//!   If there is no cover at all that can be reached, the log says so.
//! - Something a service does not take, a value it cannot use or no target at
//!   all is an error; there has been no call then.
//! - The devices are asked at the same time. If one of them could not be, or has
//!   not done it, the others have been asked all the same, and the call returns
//!   the error. A mistake in an adapter is one of its device as well.
//! - The general services pass a call on to the domains of its entities, and
//!   leave out what has no such service ([`general`]).
//!
//! What Home Assistant has and this home does not is refused like anything
//! unknown, so that nobody takes it for done.

mod alarm_control_panel;
mod button;
pub mod callers;
mod climate;
mod cover;
mod date;
mod fan;
mod general;
mod humidifier;
mod lawn_mower;
mod light;
mod lock;
mod media_player;
mod number;
pub mod pattern;
mod scene;
mod select;
mod siren;
mod switch;
mod target;
mod text;
mod update;
mod vacuum;
mod valve;
mod water_heater;

use crate::home::Inner;
use crate::service::{Asked, Entity, Field, Fields, Whom};
use crate::{Attributes, Clock, Command, Control, ControlError, Refused, RegistryEntry};
use cave_home_automation::service::{ServiceHandler, ServiceResponse, service_handler};
use cave_home_automation::{
    Context, HassError, HassResult, ServiceCall, ServiceRegistry, SupportsResponse,
};
use futures::FutureExt;
use futures::future::{BoxFuture, join_all};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::mem::take;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Weak};
use std::time::Duration;
use target::Target;

/// The services of all domains that have entities.
const KINDS: [&Kind; 23] = [
    &light::LIGHT,
    &switch::SWITCH,
    &cover::COVER,
    &climate::CLIMATE,
    &lock::LOCK,
    &fan::FAN,
    &button::BUTTON,
    &select::SELECT,
    &number::NUMBER,
    &scene::SCENE,
    &valve::VALVE,
    &water_heater::WATER_HEATER,
    &text::TEXT,
    &siren::SIREN,
    &alarm_control_panel::ALARM,
    &media_player::MEDIA_PLAYER,
    &humidifier::HUMIDIFIER,
    &vacuum::VACUUM,
    &lawn_mower::LAWN_MOWER,
    &update::UPDATE,
    &date::DATE,
    &date::TIME,
    &date::DATETIME,
];

/// What there is to ask of the entities of one domain.
struct Kind {
    domain: &'static str,
    services: &'static [Service],
    /// What an entity can do that does not say so (`supported_features`), going
    /// by what else it says.
    features: fn(&Attributes) -> u32,
}

/// A service of the home for the entities of one domain. It asks them with a
/// [`Command`].
struct Service {
    name: &'static str,
    /// What it takes besides whom it is for, in groups.
    takes: &'static [&'static [&'static str]],
    /// What an entity has to be able to do: all of one of these. Every entity
    /// of the domain can do it if there is none.
    needs: &'static [u32],
    /// Read what a call says.
    read: fn(Fields<'_>) -> Result<Choose, String>,
}

/// What an entity is asked for, or why it cannot be.
type Choose = Box<dyn Fn(&Entity) -> Result<Command, ControlError> + Send + Sync>;

/// A service that takes nothing besides whom it is for, and for which an entity
/// needs all of one of `needs`.
const fn plain(
    name: &'static str,
    needs: &'static [u32],
    read: fn(Fields<'_>) -> Result<Choose, String>,
) -> Service {
    Service {
        name,
        takes: &[],
        needs,
        read,
    }
}

impl Service {
    /// Whether it takes the field `name`, besides whom it is for.
    fn knows(&self, name: &str) -> bool {
        self.takes.iter().any(|group| group.contains(&name))
    }
}

/// This command, whatever the entity does at the moment.
fn always(command: Command) -> Choose {
    Box::new(move |_| Ok(command.clone()))
}

/// Whether a cover or a valve is closed, as it says itself or by its position.
/// One that has just begun to open still is.
fn is_closed(device: &Entity) -> bool {
    let said = device.state.attributes.get("is_closed");
    said.and_then(Value::as_bool)
        .unwrap_or_else(|| device.is("closed") || device.number("current_position") == Some(0.0))
}

/// `value`, which is at least 0, as a byte.
fn byte(value: f64) -> u8 {
    (0..=u8::MAX)
        .rev()
        .find(|byte| f64::from(*byte) <= value)
        .unwrap_or_default()
}

/// The seconds in `field`: at least none, and not more than a light and a scene
/// of Home Assistant can have (`VALID_TRANSITION`,
/// `components/light/const.py`).
fn transition(field: Field<'_>) -> Result<Duration, String> {
    let seconds = field.number()?.clamp(0.0, 6553.0);
    Ok(Duration::from_secs_f64(seconds))
}

/// A service for entities, whoever offers it.
pub struct Offer {
    pub domain: &'static str,
    pub name: &'static str,
    pub whom: Whom,
    pub takes: Vec<&'static str>,
    pub needs: &'static [u32],
    pub features: fn(&Attributes) -> u32,
    pub answers: SupportsResponse,
    pub read: Read,
}

/// Read what a call says.
pub type Read = Box<dyn Fn(Fields<'_>) -> Result<Ask, String> + Send + Sync>;
/// Ask one entity, `None` if it cannot do it. What depends on its state is
/// decided at once, and everything else is done by the answer.
pub type Ask = Box<dyn Fn(Asked, Option<Arc<dyn Control>>) -> Option<Answer> + Send + Sync>;
pub type Answer = BoxFuture<'static, Result<ServiceResponse, ControlError>>;

/// Register the services of `home` with `services`.
pub fn register(services: &ServiceRegistry, home: &Weak<Inner>) {
    for kind in KINDS {
        for service in kind.services {
            let own = Offer {
                domain: kind.domain,
                name: service.name,
                whom: Whom::Domain(kind.domain),
                takes: service.takes.concat(),
                needs: service.needs,
                features: kind.features,
                answers: SupportsResponse::None,
                read: Box::new(|fields| (service.read)(fields).map(by_command)),
            };
            offer(services, home, own);
        }
    }
    general::register(services, home);
}

/// What an entity of `domain` can do that has said `said` and no
/// `supported_features`.
pub fn features(domain: &str, said: &Attributes) -> u32 {
    let kind = KINDS.iter().find(|kind| kind.domain == domain);
    kind.map_or(0, |kind| (kind.features)(said))
}

/// Whether `domain.name` is a service of the home itself.
pub fn is_own(domain: &str, name: &str) -> bool {
    general::is_own(domain, name) || find(domain, name).is_some()
}

/// The service `domain.name` of the home for the entities of one domain.
fn find(domain: &str, name: &str) -> Option<&'static Service> {
    let kind = KINDS.iter().find(|kind| kind.domain == domain)?;
    kind.services.iter().find(|service| service.name == name)
}

/// Ask with the command that `choose` finds. An entity without a [`Control`]
/// cannot do anything.
fn by_command(choose: Choose) -> Ask {
    Box::new(move |asked, control| {
        let control = control?;
        // Now, as long as the entity is as it says.
        let command = match choose(&asked.entity) {
            Err(ControlError::NotSupported) => return None,
            command => command,
        };
        Some(Box::pin(async move {
            control.command(command?).await?;
            Ok(None)
        }))
    })
}

/// Register `offer` with `services`. Returns the handler, which tells it from
/// another one under the same name.
pub fn offer(services: &ServiceRegistry, home: &Weak<Inner>, offer: Offer) -> ServiceHandler {
    let (domain, name, answers) = (offer.domain, offer.name, offer.answers);
    let offer = Arc::new(offer);
    let handler = {
        let (home, offer) = (home.clone(), offer.clone());
        service_handler(move |call| carry_out(home.clone(), offer.clone(), call))
    };
    let home = home.clone();
    let check = move |data: &Value| {
        let checked = checked(&offer, data, running(&home)?.states.clock());
        checked.map_err(|why| invalid(domain, name, &why))
    };
    services.register(
        domain,
        name,
        handler.clone(),
        Some(Arc::new(check)),
        answers,
    );
    handler
}

/// The error for a call of `domain.service` that is none.
fn invalid(domain: &str, service: &str, why: &str) -> HassError {
    HassError::ServiceValidationError(format!("{domain}.{service} {why}"))
}

/// The `data` of a call of `offer`, with whom it is for in one form.
fn checked(offer: &Offer, data: &Value, clock: &Clock) -> Result<Value, String> {
    let mut fields = named_values(data)?;
    let is_known = |name: &str| offer.takes.contains(&name) || target::TARGETS.contains(&name);
    if let Some(name) = fields.keys().find(|name| !is_known(name)) {
        return Err(format!("does not take `{name}`"));
    }
    let target = Target::read(&fields)?.ok_or_else(|| {
        "needs an `entity_id`, an `area_id` or a `device_id`: whom it is for".to_owned()
    })?;
    // Only whether it can be read.
    drop((offer.read)(Fields::new(&fields, clock))?);
    target.write(&mut fields);
    Ok(Value::Object(fields))
}

/// The names and values in `data`. A call without any has none.
fn named_values(data: &Value) -> Result<Map<String, Value>, String> {
    match data {
        Value::Null => Ok(Map::new()),
        Value::Object(fields) => Ok(fields.clone()),
        _ => Err("takes names with values".to_owned()),
    }
}

/// Carry out a call of `offer`. The answer has that of each entity by its id.
async fn carry_out(
    home: Weak<Inner>,
    offer: Arc<Offer>,
    call: ServiceCall,
) -> HassResult<ServiceResponse> {
    // The home is not held while the entities are asked.
    let asked = asked(&*running(&home)?, &offer, &call)?.into_iter();
    let answers = asked.map(|one| async move {
        let answer = AssertUnwindSafe(one.answer).catch_unwind().await;
        (one.id, one.is_named, answer.unwrap_or_else(|_| mistake()))
    });
    let (mut said, mut failed) = (Map::new(), Vec::new());
    for (id, is_named, answer) in join_all(answers).await {
        match answer {
            Ok(answer) => drop(said.insert(id, answer.unwrap_or_default())),
            // Nobody has meant it.
            Err(ControlError::NotSupported) if !is_named => {}
            Err(error) => failed.push(format!("{id}: {error}")),
        }
    }
    if !failed.is_empty() {
        return Err(HassError::Other(failed.join("; ")));
    }
    if call.return_response && said.is_empty() {
        let why = "has nobody to give an answer".to_owned();
        return Err(invalid(offer.domain, offer.name, &why));
    }
    Ok(call.return_response.then_some(Value::Object(said)))
}

/// The answer of a device whose adapter has a mistake in it. The others are
/// asked all the same.
fn mistake() -> Result<ServiceResponse, ControlError> {
    let why = "the part of your home that speaks with it has failed";
    Err(ControlError::NotDone(why.to_owned()))
}

/// An entity that is asked for something as soon as somebody waits for the
/// answer.
struct Waiting {
    id: String,
    /// Whether the call names it.
    is_named: bool,
    answer: Answer,
}

/// Somebody whom a call is for, and the way to it.
struct Reached {
    entity: Entity,
    /// Whether the call names it.
    is_named: bool,
    control: Option<Arc<dyn Control>>,
}

/// The entities that `call` is for, each with what it is asked for.
fn asked(home: &Inner, offer: &Offer, call: &ServiceCall) -> HassResult<Vec<Waiting>> {
    let refused = |why: String| invalid(offer.domain, offer.name, &why);
    let fields = named_values(&call.data).map_err(refused)?;
    let target = Target::read(&fields).map_err(refused)?;
    let target = target.ok_or_else(|| refused("is for nobody".to_owned()))?;
    let ask = (offer.read)(Fields::checked(&fields, home.states.clock())).map_err(refused)?;

    // What is asked may go by the state, which must not change meanwhile.
    let _turn = home.turn().map_err(HassError::msg)?;
    let mut asked = Vec::new();
    for one in there(home, offer, &target, &call.context) {
        let (entity, is_named) = (one.entity, one.is_named);
        let features = entity.features();
        let features = features.unwrap_or_else(|| (offer.features)(&entity.state.attributes));
        let mut needs = offer.needs.iter();
        let can = offer.needs.is_empty() || needs.any(|needs| features & needs == *needs);
        let id = entity.id.clone();
        let asks = Asked {
            entity,
            is_named,
            context: call.context.clone(),
            wants_answer: call.return_response,
        };
        if let Some(answer) = can.then(|| ask(asks, one.control)).flatten() {
            asked.push(Waiting {
                id,
                is_named,
                answer,
            });
        } else if is_named {
            let error = ControlError::NotSupported;
            return Err(HassError::Other(format!("{id}: {error}")));
        }
    }
    Ok(asked)
}

/// Whoever `offer` is for and `target` stands for, if it can be reached. The log
/// says who of those that are named is not among them, and if there is nobody at
/// all, other than by the will of whoever has left them out.
fn there(home: &Inner, offer: &Offer, target: &Target, context: &Context) -> Vec<Reached> {
    let call = || home.callers.call(offer.domain, offer.name, context);
    let mut found = target.found(home);
    let (mut there, mut of_others) = (Vec::new(), Vec::new());
    for (id, is_named) in take(&mut found.entities) {
        let known = home.known.read().entities.get(&id);
        let is_of_others = known.as_ref().is_some_and(|known| !offer.whom.has(known));
        if is_of_others {
            of_others.extend(is_named.then_some(id));
        } else if let Some((entity, control)) = known.and_then(|known| home.reachable(known)) {
            there.push(Reached {
                entity,
                is_named,
                control,
            });
        } else {
            found.missing.extend(is_named.then_some(id));
        }
    }
    if !of_others.is_empty() {
        let others = of_others.join(", ");
        tracing::warn!(target: "cave_home_hub", "{} is not for {others}", call());
    }
    found.say(call);
    let places = found.places();
    let could_be_there = |id: &String| {
        let known = home.known.read().entities.get(id);
        let known = known.filter(|known| offer.whom.has(known));
        known.is_some_and(|known| home.reachable(known).is_some())
    };
    let is_said =
        !of_others.is_empty() || !found.is_whole() || found.left_out.iter().any(could_be_there);
    if there.is_empty() && !is_said && !places.is_empty() {
        tracing::warn!(
            target: "cave_home_hub",
            "{} for {places}: there is no `{}` that can be reached",
            call(),
            offer.whom.domain()
        );
    }
    there
}

impl Inner {
    /// Every entity that has been added, none of them named.
    fn everything(&self) -> BTreeMap<String, bool> {
        let adapters = self.adapters.lock();
        adapters.keys().map(|id| (id.clone(), false)).collect()
    }

    /// The entity `known` and the way to it, if it can be reached.
    fn reachable(&self, known: RegistryEntry) -> Option<(Entity, Option<Arc<dyn Control>>)> {
        let id = known.entity_id.as_str();
        let state = self.states.get(id).filter(|_| self.is_available(id))?;
        let adapter = self.adapters.lock().get(id).cloned()?;
        let entity = Entity {
            id: known.entity_id,
            platform: known.platform,
            unique_id: known.unique_id,
            state,
            was_closing: adapter.was_closing,
        };
        Some((entity, adapter.control))
    }
}

/// The home, unless it is gone.
fn running(home: &Weak<Inner>) -> HassResult<Arc<Inner>> {
    home.upgrade()
        .ok_or_else(|| HassError::msg(Refused::Stopped))
}
