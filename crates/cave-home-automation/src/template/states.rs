// SPDX-License-Identifier: Apache-2.0
//! The states of the home in a template: `states('light.hall')`,
//! `states.light`, and what there is to say about one of them.
//!
//! # Upstream: `homeassistant/helpers/template/states.py`, `extensions/state.py`

use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, Weak};

use minijinja::value::{Enumerator, Object, ObjectRepr, Rest, Value, ValueKind};
use minijinja::{Environment, Error};
use serde_json::Value as Json;

use super::dates::Stamp;
use super::python::{Given, error, is_equal, is_iterable};
use super::{seen, work};
use crate::clock::Clock;
use crate::context::Context;
use crate::state::{STATE_UNAVAILABLE, STATE_UNKNOWN, State, StateMachine};

/// The states a template looks at. They hold the templates, not the other way
/// around.
pub type Home = Weak<StateMachine>;

pub fn there(home: &Home) -> Result<Arc<StateMachine>, Error> {
    home.upgrade().ok_or_else(|| error("the home is gone"))
}

/// The state of `id`. The template is asked again when it changes.
fn state_of(home: &Home, id: &str) -> Result<Option<State>, Error> {
    seen::entity(id);
    Ok(there(home)?.get(id))
}

/// All states, or those of one domain, by their ids.
fn all(home: &Home, domain: Option<&str>) -> Result<Vec<State>, Error> {
    match domain {
        Some(domain) => seen::domain(domain),
        None => seen::everything(),
    }
    // Nobody looks once it was too much: a loop goes on behind an error here.
    work::goes_through(0)?;
    let mut all = there(home)?.all(domain);
    work::goes_through(all.len())?;
    all.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
    Ok(all)
}

/// `state` for a template, by the clock of the home.
pub fn shown(state: State, clock: &Clock) -> Value {
    Value::from_object(Shown {
        state,
        clock: clock.clone(),
    })
}

/// A state as `State.as_dict` of Home Assistant gives it.
pub fn as_dict(state: &State, clock: &Clock) -> Value {
    let moment = |moment| Value::from(Stamp::utc(moment, clock).iso("T"));
    let fields = [
        ("entity_id", Value::from(state.entity_id.clone())),
        ("state", Value::from(state.state.clone())),
        ("attributes", attributes(state, clock)),
        ("last_changed", moment(state.last_changed)),
        ("last_reported", moment(state.last_reported)),
        ("last_updated", moment(state.last_updated)),
        ("context", context(&state.context)),
    ];
    fields.into_iter().collect()
}

/// The attributes of `state`. When a rule or a script has begun the last time
/// is a point in time there, not a text.
fn attributes(state: &State, clock: &Clock) -> Value {
    let one =
        |(name, value): (&String, &Json)| (name.clone(), of_attribute(state, clock, name, value));
    state.attributes.iter().map(one).collect()
}

fn of_attribute(state: &State, clock: &Clock, name: &str, value: &Json) -> Value {
    let is_moment =
        name == "last_triggered" && matches!(state.domain.as_str(), "automation" | "script");
    let moment = value.as_str().filter(|_| is_moment);
    let moment = moment.and_then(|text| super::dates::stamp_in(text, clock));
    moment.map_or_else(|| Value::from_serialize(value), Value::from_object)
}

/// The attribute `name` of the entity `id`.
fn attribute_of(home: &Home, id: &str, name: &str) -> Result<Option<Value>, Error> {
    let state = state_of(home, id)?;
    let clock = there(home)?.clock().clone();
    Ok(state.and_then(|state| {
        let value = state.attributes.get(name)?;
        Some(of_attribute(&state, &clock, name, value))
    }))
}

pub fn context(context: &Context) -> Value {
    let text = |text: &Option<String>| Value::from(text.clone());
    let fields = [
        ("id", Value::from(context.id.clone())),
        ("parent_id", text(&context.parent_id)),
        ("user_id", text(&context.user_id)),
    ];
    fields.into_iter().collect()
}

struct Shown {
    state: State,
    clock: Clock,
}

impl fmt::Debug for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<state {}={}>", self.state.entity_id, self.state.state)
    }
}

impl Object for Shown {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let state = &self.state;
        let moment = |moment| Value::from_object(Stamp::utc(moment, &self.clock));
        Some(match key.as_str()? {
            "entity_id" => Value::from(state.entity_id.clone()),
            "state" => Value::from(state.state.clone()),
            "attributes" => attributes(state, &self.clock),
            "last_changed" => moment(state.last_changed),
            "last_updated" => moment(state.last_updated),
            "last_reported" => moment(state.last_reported),
            "context" => context(&state.context),
            "domain" => Value::from(state.domain.clone()),
            "object_id" => Value::from(state.object_id.clone()),
            "name" => Value::from(state.name()),
            "state_with_unit" => Value::from(with_unit(state)),
            _ => return None,
        })
    }
}

fn with_unit(state: &State) -> String {
    let unit = state.attributes.get("unit_of_measurement");
    unit.and_then(|unit| unit.as_str())
        .filter(|unit| !unit.is_empty())
        .map_or_else(
            || state.state.clone(),
            |unit| format!("{} {unit}", state.state),
        )
}

/// The word `states`.
#[derive(Debug)]
struct AllStates(Home);

/// `states.light`
#[derive(Debug)]
struct Domain(Home, String);

fn values(home: &Home, domain: Option<&str>) -> Enumerator {
    let Ok(clock) = there(home).map(|home| home.clock().clone()) else {
        return Enumerator::Empty;
    };
    let all = all(home, domain).unwrap_or_default().into_iter();
    Enumerator::Values(all.map(|state| shown(state, &clock)).collect())
}

fn one(home: &Home, id: &str) -> Value {
    let state = state_of(home, id).ok().flatten();
    let clock = there(home).ok().map(|home| home.clock().clone());
    match (state, clock) {
        (Some(state), Some(clock)) => shown(state, &clock),
        _ => Value::from(()),
    }
}

impl Object for AllStates {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Iterable
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let name = key.as_str()?;
        Some(if name.contains('.') {
            one(&self.0, name)
        } else {
            Value::from_object(Domain(self.0.clone(), name.to_owned()))
        })
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        values(&self.0, None)
    }

    fn call(
        self: &Arc<Self>,
        _: &minijinja::State<'_, '_>,
        args: &[Value],
    ) -> Result<Value, Error> {
        state_text(&self.0, args)
    }
}

impl Object for Domain {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Iterable
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        Some(one(&self.0, &format!("{}.{}", self.1, key.as_str()?)))
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        values(&self.0, Some(&self.1))
    }
}

/// `states('sensor.cellar')`, or with its unit.
fn state_text(home: &Home, args: &[Value]) -> Result<Value, Error> {
    let given = Given::new(Rest(args.to_vec()), &["entity_id", "rounded", "with_unit"])?;
    let id = given.get("entity_id");
    let id = id.as_ref().and_then(Value::as_str);
    let id = id.ok_or_else(|| error("`states` needs the id of an entity"))?;
    let has_unit = given.get("with_unit").is_some_and(|unit| unit.is_true());
    let state = state_of(home, id)?;
    Ok(Value::from(match state {
        None => STATE_UNKNOWN.to_owned(),
        Some(state) if has_unit => with_unit(&state),
        Some(state) => state.state,
    }))
}

/// The functions for states can stand behind a list as well, as a filter or
/// as a test: `select('is_state', 'on')`, `map('states')`.
pub fn register(env: &mut Environment<'static>, home: &Home) {
    env.add_global("states", Value::from_object(AllStates(home.clone())));
    let states = home.clone();
    env.add_filter("states", move |id: Value, rest: Rest<Value>| {
        let mut args = vec![id];
        args.extend(rest.0);
        state_text(&states, &args)
    });

    let states = home.clone();
    let is_state = move |id: &str, wanted: Value| -> Result<bool, Error> {
        let state = state_of(&states, id)?;
        Ok(state.is_some_and(|state| is_one_of(&state.state, &wanted)))
    };
    env.add_function("is_state", is_state.clone());
    env.add_test("is_state", is_state);

    let states = home.clone();
    let has_value = move |id: &str| -> Result<bool, Error> {
        let is_one =
            |state: State| !matches!(state.state.as_str(), STATE_UNAVAILABLE | STATE_UNKNOWN);
        Ok(state_of(&states, id)?.is_some_and(is_one))
    };
    env.add_function("has_value", has_value.clone());
    env.add_filter("has_value", has_value.clone());
    env.add_test("has_value", has_value);

    let states = home.clone();
    let attribute = move |id: &str, name: &str| -> Result<Value, Error> {
        let value = attribute_of(&states, id, name)?;
        Ok(value.unwrap_or_else(|| Value::from(())))
    };
    env.add_function("state_attr", attribute.clone());
    env.add_filter("state_attr", attribute);

    let states = home.clone();
    let is_attribute = move |id: &str, name: &str, wanted: Value| -> Result<bool, Error> {
        let value = attribute_of(&states, id, name)?;
        Ok(value.is_some_and(|value| is_equal(&value, &wanted)))
    };
    env.add_function("is_state_attr", is_attribute.clone());
    env.add_test("is_state_attr", is_attribute);

    let states = home.clone();
    let expand = move |given: Rest<Value>| expanded(&states, given.0);
    env.add_function("expand", expand.clone());
    env.add_filter("expand", expand);
}

/// Whether `state` is the one that is wanted, or one of a list of them.
///
/// # Upstream: `homeassistant/helpers/template/extensions/state.py::is_state`
fn is_one_of(state: &str, wanted: &Value) -> bool {
    let is_it = |wanted: &Value| wanted.as_str() == Some(state);
    is_it(wanted)
        || (wanted.kind() == ValueKind::Seq
            && wanted
                .try_iter()
                .is_ok_and(|mut wanted| wanted.any(|wanted| is_it(&wanted))))
}

/// The states of the entities in `search`, with those of the members in the
/// place of a group.
///
/// # Upstream: `homeassistant/helpers/template/extensions/state.py::expand`
fn expanded(home: &Home, mut search: Vec<Value>) -> Result<Value, Error> {
    let clock = there(home)?.clock().clone();
    // In the order in which they are found, each of them once.
    let mut found: Vec<State> = Vec::new();
    let mut groups: BTreeSet<String> = BTreeSet::new();
    while let Some(next) = search.pop() {
        let state = if let Some(id) = next.as_str() {
            state_of(home, id)?
        } else if let Some(shown) = next.downcast_object_ref::<Shown>() {
            Some(shown.state.clone())
        } else {
            if is_iterable(&next) {
                search.extend(next.try_iter()?);
            }
            continue;
        };
        let Some(state) = state else { continue };
        let members = match state.domain.as_str() {
            "group" => Some("entity_id"),
            "zone" => Some("persons"),
            _ => None,
        };
        if let Some(members) = members {
            // A group can be a member of itself.
            if groups.insert(state.entity_id.clone()) {
                let members = state.attributes.get(members).map(Value::from_serialize);
                search.extend(members);
            }
        } else if !found.iter().any(|known| known.entity_id == state.entity_id) {
            seen::entity(&state.entity_id);
            found.push(state);
        }
    }
    Ok(found
        .into_iter()
        .map(|state| shown(state, &clock))
        .collect())
}
