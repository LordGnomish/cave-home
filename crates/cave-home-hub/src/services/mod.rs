// SPDX-License-Identifier: Apache-2.0
//! The services of the home: what the devices of each kind can be asked for,
//! and the general ones of `homeassistant`.
//!
//! A service asks devices and never sets a state: the state changes when a
//! device reports it. For the rest they behave as in Home Assistant, release
//! 2026.5.2 (`helpers/service.py`, `helpers/target.py`,
//! `helpers/config_validation.py`, and `__init__.py` of the components):
//!
//! - A call is for entities, rooms or devices ([`target`]). `entity_id` is one
//!   id, several with commas between them, or a list, in small letters or not;
//!   `all` alone is every entity of the domain, `none` is nobody. `area_id` and
//!   `device_id` are one id or a list.
//! - Of the entities that are named, those that do not exist, belong to
//!   another domain or are not available are left out. The log names them, and
//!   the call goes on for the others. One that cannot do what the call is about
//!   is an error, and nobody is asked then.
//! - Of those that are found through a room or a device, whatever cannot do it
//!   is left out without a word: whoever opens the covers of a room does not
//!   mean its lamps.
//! - Something a service does not take, a value it cannot use or no target at
//!   all is an error; there has been no call then.
//! - The devices are asked at the same time. If one of them could not be, the
//!   others have been all the same, and the call returns the error.
//! - The general services pass a call on to the domains of its entities, and
//!   leave out what has no such service.
//!
//! What Home Assistant has and this home does not is refused like anything
//! unknown, so that nobody takes it for done.

mod button;
mod climate;
mod cover;
mod fan;
mod fields;
mod general;
mod light;
mod lock;
mod number;
mod scene;
mod select;
mod switch;
mod target;

use crate::home::Inner;
use crate::{Command, Control, ControlError, Refused};
use cave_home_automation::service::{ServiceResponse, service_handler};
use cave_home_automation::{
    HassError, HassResult, ServiceCall, ServiceRegistry, State, SupportsResponse,
};
use fields::Fields;
use futures::future::join_all;
use serde_json::{Map, Value};
use std::sync::{Arc, Weak};
use target::Target;

/// The services of all domains that have entities.
const KINDS: [&Kind; 10] = [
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
];

/// What there is to ask of the entities of one domain.
struct Kind {
    domain: &'static str,
    services: &'static [Service],
    /// What an entity can do that does not say so (`supported_features`).
    features: fn(&Entity) -> u32,
}

/// A service for the entities of one domain.
struct Service {
    name: &'static str,
    /// What it takes besides whom it is for, in groups.
    takes: &'static [&'static [&'static str]],
    /// What an entity has to be able to do: all of one of these. Every entity
    /// of the domain can do it if there is none.
    needs: &'static [u32],
    /// Read what a call says.
    read: fn(Fields<'_>) -> Result<Ask, String>,
}

/// What a call asks of one entity, or why it cannot.
type Ask = Box<dyn Fn(&Entity) -> Result<Command, String> + Send + Sync>;

/// A service that takes nothing besides whom it is for, and for which an entity
/// needs all of one of `needs`.
const fn plain(
    name: &'static str,
    needs: &'static [u32],
    read: fn(Fields<'_>) -> Result<Ask, String>,
) -> Service {
    Service {
        name,
        takes: &[],
        needs,
        read,
    }
}

/// An entity as its device has reported it.
struct Entity {
    state: State,
    /// Whether it last moved down (`_cover_is_last_toggle_direction_open`,
    /// `components/cover/__init__.py`).
    was_closing: bool,
}

impl Entity {
    fn is(&self, state: &str) -> bool {
        self.state.state == state
    }

    fn number(&self, attribute: &str) -> Option<f64> {
        self.state.attributes.get(attribute)?.as_f64()
    }

    fn features(&self) -> Option<u32> {
        let features = self.state.attributes.get("supported_features")?.as_u64()?;
        u32::try_from(features).ok()
    }

    /// Whether it has said that it can do `feature`.
    fn can(&self, feature: u32) -> bool {
        self.features()
            .is_some_and(|features| features & feature != 0)
    }

    /// The words in the attribute `name`, a list.
    fn words(&self, name: &str) -> Vec<&str> {
        let list = self.state.attributes.get(name).and_then(Value::as_array);
        let words = list.into_iter().flatten().filter_map(Value::as_str);
        words.collect()
    }

    /// `word`, the field `name`, if it is in the attribute `list`.
    fn one_of(&self, list: &str, name: &str, word: &str) -> Result<String, String> {
        let known = self.words(list);
        if known.is_empty() {
            Err(format!("the device has no `{list}`"))
        } else if known.contains(&word) {
            Ok(word.to_owned())
        } else {
            let known = known.join("`, `");
            Err(format!("the device takes `{known}` for `{name}`"))
        }
    }

    /// `value`, the field `name`, if it is not beyond the limits that are in
    /// the attributes `least` and `most`, or the ones given here.
    fn within(
        &self,
        name: &str,
        value: f64,
        least: (&str, f64),
        most: (&str, f64),
    ) -> Result<f64, String> {
        let limit = |(attribute, usual)| self.number(attribute).unwrap_or(usual);
        let (least, most) = (limit(least), limit(most));
        if (least..=most).contains(&value) {
            Ok(value)
        } else {
            Err(format!("the device takes {least} to {most} for `{name}`"))
        }
    }
}

/// Register the services of `home` with `services`.
pub fn register(services: &ServiceRegistry, home: &Weak<Inner>) {
    for kind in KINDS {
        for service in kind.services {
            let home = home.clone();
            services.register(
                kind.domain,
                service.name,
                service_handler(move |call| ask(home.clone(), kind, service, call)),
                Some(Arc::new(move |data| {
                    checked(service, data).map_err(|why| invalid(kind.domain, service.name, &why))
                })),
                SupportsResponse::None,
            );
        }
    }
    general::register(services, home);
}

/// The error for a call of `domain.service` that is none.
fn invalid(domain: &str, service: &str, why: &str) -> HassError {
    HassError::ServiceValidationError(format!("{domain}.{service} {why}"))
}

/// The `data` of a call of `service`, with whom it is for in one form.
fn checked(service: &Service, data: &Value) -> Result<Value, String> {
    let mut fields = named_values(data)?;
    let groups = service.takes.iter().copied().chain([&target::TARGETS[..]]);
    let unknown = fields
        .keys()
        .find(|name| !groups.clone().any(|group| group.contains(&name.as_str())));
    if let Some(name) = unknown {
        return Err(format!("does not take `{name}`"));
    }
    let target = Target::read(&fields)?.ok_or_else(|| {
        "needs an `entity_id`, an `area_id` or a `device_id`: whom it is for".to_owned()
    })?;
    // Only whether it can be read.
    drop((service.read)(Fields::new(&fields))?);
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

/// What one device is asked for.
struct Asked {
    entity_id: String,
    control: Arc<dyn Control>,
    command: Result<Command, String>,
}

/// Carry out a call of `service`.
async fn ask(
    home: Weak<Inner>,
    kind: &'static Kind,
    service: &'static Service,
    call: ServiceCall,
) -> HassResult<ServiceResponse> {
    // The home is not held while the devices are asked.
    let commands = commands(&*running(&home)?, kind, service, &call)?;
    let answers = join_all(commands.into_iter().map(|asked| async move {
        let answer = match asked.command {
            Ok(command) => {
                let answer = asked.control.command(command).await;
                answer.map_err(|error| error.to_string())
            }
            Err(why) => Err(why),
        };
        answer.map_err(|why| format!("{}: {why}", asked.entity_id))
    }))
    .await;
    let failed: Vec<String> = answers.into_iter().filter_map(Result::err).collect();
    if failed.is_empty() {
        Ok(None)
    } else {
        Err(HassError::Other(failed.join("; ")))
    }
}

/// The devices that `call` is for, and what each of them is asked for.
fn commands(
    home: &Inner,
    kind: &Kind,
    service: &Service,
    call: &ServiceCall,
) -> HassResult<Vec<Asked>> {
    let refused = |why: String| invalid(kind.domain, service.name, &why);
    let fields = named_values(&call.data).map_err(refused)?;
    let target = Target::read(&fields).map_err(refused)?;
    let target = target.ok_or_else(|| refused("is for nobody".to_owned()))?;
    let command = (service.read)(Fields::checked(&fields)).map_err(refused)?;

    // What is asked may go by the state, which must not change meanwhile.
    let _turn = home.turn().map_err(HassError::msg)?;
    let (named, mut missing) = target.entities(home);
    let adapters = home.adapters.lock();
    let wanted = named.unwrap_or_else(|| adapters.keys().map(|id| (id.clone(), false)).collect());
    let mut there = Vec::new();
    for (id, is_named) in wanted {
        let is_of_kind = id
            .split_once('.')
            .is_some_and(|(domain, _)| domain == kind.domain);
        let adapter = adapters.get(&id).filter(|_| is_of_kind);
        let state = home.states.get(&id).filter(|_| home.is_available(&id));
        if let Some((adapter, state)) = adapter.zip(state) {
            there.push((id, is_named, adapter, state));
        } else if is_named {
            missing.push(id);
        }
    }
    if !missing.is_empty() {
        tracing::warn!(
            target: "cave_home_hub",
            "{}.{}: {} missing or not available",
            kind.domain,
            service.name,
            missing.join(", ")
        );
    }
    let mut commands = Vec::new();
    for (entity_id, is_named, adapter, state) in there {
        let was_closing = adapter.was_closing;
        let entity = Entity { state, was_closing };
        let features = entity
            .features()
            .unwrap_or_else(|| (kind.features)(&entity));
        let mut needs = service.needs.iter();
        let can = service.needs.is_empty() || needs.any(|needs| features & needs == *needs);
        if let Some(control) = adapter.control.as_ref().filter(|_| can) {
            commands.push(Asked {
                entity_id,
                control: control.clone(),
                command: command(&entity),
            });
        } else if is_named {
            let error = ControlError::NotSupported;
            return Err(HassError::Other(format!("{entity_id}: {error}")));
        }
    }
    drop(adapters);
    Ok(commands)
}

/// The home, unless it is gone.
fn running(home: &Weak<Inner>) -> HassResult<Arc<Inner>> {
    home.upgrade()
        .ok_or_else(|| HassError::msg(Refused::Stopped))
}
