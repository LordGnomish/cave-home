// SPDX-License-Identifier: Apache-2.0
//! What a group says, going by what its members say.
//!
//! Nothing here knows a home: it gets the states of the members and returns what
//! the group shows, as `components/group/<domain>.py` of Home Assistant finds it
//! out.

mod light;
mod moving;
pub mod old;
mod players;
mod sensor;

use crate::config::Kind;
use cave_home_hub::{Attributes, State};
use serde_json::{Value, json};

pub use sensor::{Calculation, Sensor};

pub const UNAVAILABLE: &str = "unavailable";
pub const UNKNOWN: &str = "unknown";

/// A member, and what it says if it is there.
pub type Member = (String, Option<State>);

/// What a group shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shown {
    pub is_available: bool,
    /// `None` is `unknown`.
    pub state: Option<String>,
    pub attributes: Attributes,
}

/// What a group knows from before.
#[derive(Debug, Default)]
pub struct Before {
    pub old: old::Seen,
    /// The last time that its button was pressed or that something happened,
    /// and what is to be said about that.
    pub last: Option<(String, Attributes)>,
    /// The units that a sensor has begun with.
    pub allowed: Option<sensor::Allowed>,
}

/// Whether a group is as its members are if any of them is, or only if all are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Any,
    All,
}

impl Mode {
    pub fn of(self, mut is: impl Iterator<Item = bool>) -> bool {
        match self {
            Self::Any => is.any(|is| is),
            Self::All => is.all(|is| is),
        }
    }
}

/// The members of a group that are there.
pub struct Members<'m>(pub Vec<&'m State>);

impl<'m> Members<'m> {
    fn of(members: &'m [Member]) -> Self {
        Self(
            members
                .iter()
                .filter_map(|(_, state)| state.as_ref())
                .collect(),
        )
    }

    /// Any of them can be reached.
    fn is_available(&self) -> bool {
        self.0.iter().any(|one| one.state != UNAVAILABLE)
    }

    /// They say something, any of them or all.
    fn are_known(&self, mode: Mode) -> bool {
        mode.of(self.0.iter().map(|one| is_known(one)))
    }

    fn any_is(&self, state: &str) -> bool {
        self.0.iter().any(|one| one.state == state)
    }

    /// Whether any of them only guesses its state.
    fn is_assumed(&self) -> bool {
        let assumed = |one: &&State| is_true(one.attributes.get("assumed_state"));
        self.0.iter().any(assumed)
    }

    /// Those that have said that they can do any of `features`.
    fn that_can(&self, features: u64) -> Self {
        let can = |one: &&&State| features_of(one) & features != 0;
        Self(self.0.iter().filter(can).copied().collect())
    }

    /// What they say for `name`, those that say something.
    fn values(&self, name: &str) -> Vec<&'m Value> {
        let values = self.0.iter().filter_map(|one| one.attributes.get(name));
        values.filter(|value| !value.is_null()).collect()
    }

    fn numbers(&self, name: &str) -> Vec<f64> {
        let values = self.values(name).into_iter();
        values.filter_map(Value::as_f64).collect()
    }

    /// The mean of what they say for `name`: that of a single one as it is, and
    /// of several without what is behind the point.
    fn mean(&self, name: &str) -> Option<Value> {
        let values = self.values(name);
        if let [only] = values.as_slice() {
            return Some((*only).clone());
        }
        let numbers = self.numbers(name);
        (!numbers.is_empty()).then(|| json!(whole(average(&numbers))))
    }

    /// What most of them say for `name`, the first of those that are as many.
    fn most(&self, name: &str) -> Option<Value> {
        most_of(&self.values(name)).cloned()
    }
}

fn is_known(state: &State) -> bool {
    !matches!(state.state.as_str(), UNKNOWN | UNAVAILABLE)
}

fn is_true(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool).unwrap_or_default()
}

/// What `state` can do, as the home sees it (`supported_features`).
pub fn features_of(state: &State) -> u64 {
    let said = state.attributes.get("supported_features");
    said.and_then(Value::as_u64)
        .unwrap_or_else(|| cave_home_hub::feature::usual(&state.domain, &state.attributes).into())
}

/// What is there most often, the first of those that are as many.
fn most_of<'v>(values: &[&'v Value]) -> Option<&'v Value> {
    let count = |value: &Value| values.iter().filter(|other| **other == value).count();
    let mut best: Option<(&'v Value, usize)> = None;
    for value in values {
        let count = count(value);
        if best.is_none_or(|(_, most)| count > most) {
            best = Some((value, count));
        }
    }
    best.map(|(value, _)| value)
}

fn average(numbers: &[f64]) -> f64 {
    numbers.iter().sum::<f64>() / f64::from(u32::try_from(numbers.len()).unwrap_or(u32::MAX))
}

/// `number` without what is behind the point.
fn whole(number: f64) -> i64 {
    // A number of this size has nothing behind the point, and none here is so
    // large.
    format!("{:.0}", number.trunc()).parse().unwrap_or_default()
}

/// Attributes from names and values. Those without a value are left out.
fn attributes<const N: usize>(all: [(&str, Option<Value>); N]) -> Attributes {
    let there = all.into_iter();
    let there = there.filter_map(|(name, value)| Some((name.to_owned(), value?)));
    there.collect()
}

fn on_or_off(is_on: bool) -> String {
    if is_on { "on" } else { "off" }.to_owned()
}

/// What a group of this `kind` shows, whose members say this.
///
/// `changed` is the member that has changed, and what it was before.
pub fn combined(
    kind: &Kind,
    ids: &[String],
    members: &[Member],
    changed: Option<(&str, Option<&State>)>,
    before: &mut Before,
) -> Shown {
    let there = Members::of(members);
    let mut shown = match kind {
        Kind::Old(old) => return before.old.see(old, members, changed.map(|(id, _)| id)),
        Kind::Light(mode) => light::light(&there, *mode),
        Kind::Switch(mode) | Kind::Binary { mode, .. } => switch(&there, *mode),
        Kind::Cover(class) => moving::cover(&there, *class),
        Kind::Valve => moving::valve(&there),
        Kind::Fan => moving::fan(&there),
        Kind::Lock => lock(&there, ids),
        Kind::MediaPlayer => players::players(&there),
        Kind::Button => said(&there, before.last.as_ref()),
        Kind::Event => event(&there, members, changed, before),
        Kind::Sensor(sensor) => sensor::sensor(sensor, members, &mut before.allowed),
    };
    if let Kind::Binary {
        device_class: Some(class),
        ..
    } = kind
    {
        let class = json!(class);
        shown.attributes.insert("device_class".to_owned(), class);
    }
    let is_told = matches!(
        kind,
        Kind::Light(_) | Kind::Switch(_) | Kind::Cover(_) | Kind::Valve | Kind::Fan
    );
    if is_told && there.is_assumed() {
        let assumed = "assumed_state".to_owned();
        shown.attributes.insert(assumed, json!(true));
    }
    let entity_id = "entity_id".to_owned();
    shown.attributes.insert(entity_id, json!(ids));
    shown
}

fn switch(members: &Members<'_>, mode: Mode) -> Shown {
    let is_on = || mode.of(members.0.iter().map(|one| one.state == "on"));
    Shown {
        is_available: members.is_available(),
        state: members.are_known(mode).then(is_on).map(on_or_off),
        attributes: Attributes::new(),
    }
}

fn lock(members: &Members<'_>, ids: &[String]) -> Shown {
    // The first of these that any of them is.
    const FIRST: [&str; 5] = ["jammed", "opening", "locking", "open", "unlocking"];
    let is_locked = || members.0.iter().all(|one| one.state == "locked");
    let state = || {
        let first = FIRST.into_iter().find(|state| members.any_is(state));
        first.unwrap_or_else(|| if is_locked() { "locked" } else { "unlocked" })
    };
    let known = members.are_known(Mode::Any);
    Shown {
        is_available: members.is_available(),
        state: known.then(|| state().to_owned()),
        attributes: attributes([
            ("supported_features", Some(json!(1))),
            ("group_entities", Some(json!(ids))),
        ]),
    }
}

/// A group that says when something has happened last.
fn said(members: &Members<'_>, last: Option<&(String, Attributes)>) -> Shown {
    let (state, attributes) = last.cloned().unzip();
    Shown {
        is_available: members.is_available(),
        state,
        attributes: attributes.unwrap_or_default(),
    }
}

/// Something has happened to a member, a double click say, so it has happened to
/// the group.
fn event(
    there: &Members<'_>,
    members: &[Member],
    changed: Option<(&str, Option<&State>)>,
    before: &mut Before,
) -> Shown {
    // One that was away may only say what it has said already.
    let new = changed.and_then(|(id, old)| {
        old.filter(|old| is_known(old))?;
        let (_, new) = members.iter().find(|(member, _)| member == id)?;
        new.as_ref().filter(|new| is_known(new))
    });
    if let Some(new) = new {
        if let Some(kind) = new
            .attributes
            .get("event_type")
            .filter(|kind| kind.is_string())
        {
            let mut told = new.attributes.clone();
            for own in ["event_types", "device_class", "friendly_name"] {
                told.remove(own);
            }
            told.insert("event_type".to_owned(), kind.clone());
            // The moment in which it has happened there.
            before.last = Some((new.state.clone(), told));
        }
    }
    let mut shown = said(there, before.last.as_ref());
    let mut types: Vec<&str> = Vec::new();
    for list in there.values("event_types") {
        types.extend(
            list.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        );
    }
    types.sort_unstable();
    types.dedup();
    let event_types = "event_types".to_owned();
    shown.attributes.insert(event_types, json!(types));
    shown
}
