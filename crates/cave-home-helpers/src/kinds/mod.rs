// SPDX-License-Identifier: Apache-2.0
//! The kinds of helpers, each as Home Assistant has it (release 2026.5.2,
//! `components/<kind>/__init__.py`).
//!
//! A [`Helper`] knows its settings and what it is worth, and nothing of a
//! home: it is given the time and what somebody asks of it, and says what has
//! become of that. [`crate::running`] brings it into a home.

pub mod boolean;
pub mod button;
pub mod counter;
pub mod datetime;
pub mod number;
pub mod schedule;
pub mod select;
pub mod text;
pub mod timer;

use crate::config::Thing;
use crate::problem::Findings;
use crate::reader::Block;
use crate::script::Caller;
use crate::when::Now;
use crate::yaml::Node;
use crate::{scene, script};
use cave_home_hub::Attributes;
use cave_home_hub::service::Fields;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use time::OffsetDateTime;
use tokio::sync::watch;
use tokio::task::AbortHandle;

/// The data of a call of a service, by name.
pub type Data = Map<String, Value>;

/// One kind: how it is written in a file, and its services.
pub struct Kind {
    pub domain: &'static str,
    pub form: Form,
    pub services: &'static [Service],
}

/// How the section of a kind looks.
pub enum Form {
    /// Names, each with its settings.
    Named {
        /// `a` or `an`
        article: &'static str,
        /// The names of the settings, besides `name` and `icon`.
        settings: &'static [&'static str],
        read: fn(&Block<'_>, &mut Findings) -> Option<Settings>,
    },
    /// Whatever this reads. Returns the line of each.
    Own(fn(&Node, &mut Findings) -> Vec<(usize, Thing)>),
}

/// One of its services.
pub struct Service {
    pub name: &'static str,
    /// The fields it takes besides whom it is for.
    pub takes: &'static [&'static str],
    /// Looks at what a call gives for them. Returns it as the helper takes it,
    /// or why it cannot be used.
    #[cfg(test)]
    pub check: fn(&Data) -> Result<Data, String>,
    /// The same for the home, which has fields of its own kind.
    pub read: fn(Fields<'_>) -> Result<Data, String>,
    /// Whether it answers a question, and does nothing else.
    pub answers: bool,
}

/// The service with a name, the fields it takes and what looks at them.
/// One that takes nothing has only a name.
macro_rules! service {
    ($name:literal) => {
        $crate::kinds::service!(@ $name, [], |_| Ok($crate::kinds::Data::new()), false)
    };
    ($name:literal, answers) => {
        $crate::kinds::service!(@ $name, [], |_| Ok($crate::kinds::Data::new()), true)
    };
    ($name:literal, [$($field:literal),*], $check:expr) => {
        $crate::kinds::service!(@ $name, [$($field),*], $check, false)
    };
    (@ $name:literal, [$($field:literal),*], $check:expr, $answers:literal) => {
        $crate::kinds::Service {
            name: $name,
            takes: &[$($field),*],
            #[cfg(test)]
            check: $check,
            read: |fields| {
                let check: fn(&$crate::kinds::Data) -> Result<$crate::kinds::Data, String> = $check;
                check(&$crate::kinds::gathered(fields, &[$($field),*]))
            },
            answers: $answers,
        }
    };
}
pub(crate) use service;

/// What a call gives for `names`.
pub fn gathered(fields: Fields<'_>, names: &[&'static str]) -> Data {
    let given = names.iter().filter_map(|name| fields.get(name));
    given
        .map(|field| (field.name().to_owned(), field.value().clone()))
        .collect()
}

pub static KINDS: [Kind; 11] = [
    boolean::KIND,
    button::KIND,
    counter::KIND,
    datetime::KIND,
    number::KIND,
    scene::KIND,
    schedule::KIND,
    script::KIND,
    select::KIND,
    text::KIND,
    timer::KIND,
];

/// The settings of a helper.
#[derive(Debug, Clone, PartialEq)]
pub enum Settings {
    Boolean(boolean::Settings),
    Button,
    Counter(counter::Settings),
    DateTime(datetime::Settings),
    Number(number::Settings),
    Scene(scene::Settings),
    Schedule(schedule::Settings),
    Script(script::Settings),
    Select(select::Settings),
    Text(text::Settings),
    Timer(timer::Settings),
}

impl Settings {
    /// A helper with these settings, which has not begun yet.
    pub fn helper(&self, key: &str) -> Box<dyn Helper> {
        match self.clone() {
            Self::Boolean(settings) => Box::new(boolean::Switch::new(settings)),
            Self::Button => Box::new(button::Button::default()),
            Self::Counter(settings) => Box::new(counter::Counter::new(settings)),
            Self::DateTime(settings) => Box::new(datetime::DateTime::new(settings)),
            Self::Number(settings) => Box::new(number::Number::new(settings)),
            Self::Scene(settings) => Box::new(scene::Scene::new(settings)),
            Self::Schedule(settings) => Box::new(schedule::Schedule::new(settings)),
            Self::Script(settings) => Box::new(script::Script::new(key.to_owned(), settings)),
            Self::Select(settings) => Box::new(select::Select::new(settings)),
            Self::Text(settings) => Box::new(text::Text::new(settings)),
            Self::Timer(settings) => Box::new(timer::Timer::new(settings)),
        }
    }
}

/// What a helper was worth when it was saved last.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Saved {
    pub state: String,
    #[serde(default)]
    pub attributes: Attributes,
}

/// What has become of something.
#[derive(Debug, Default)]
pub struct Done {
    /// The state is to be written, even if it is the same.
    pub write: bool,
    /// What the home is told besides, after the state: the type of the event,
    /// and its data without the id of the helper.
    pub events: Vec<(&'static str, Data)>,
    /// The answer to a question.
    pub answer: Option<Value>,
    /// What is to be done in the home now that it has been written.
    pub act: Option<Act>,
}

/// Something that takes time, so that it is not done in one turn.
#[derive(Debug)]
pub enum Act {
    /// Bring entities into a state.
    Reach {
        wanted: scene::Wanted,
        /// How many seconds that may take.
        transition: Option<f64>,
    },
    /// Run the steps of a script.
    Run(script::Run),
    /// Wait until runs that have been ended are over.
    Wait(Vec<watch::Receiver<()>>),
}

impl Done {
    pub fn written() -> Self {
        Self {
            write: true,
            ..Self::default()
        }
    }
}

pub trait Helper: Send {
    /// The state and the attributes.
    fn shown(&self) -> Saved;

    /// What is written down, for [`begin`](Self::begin) after a restart.
    fn kept(&self) -> Saved {
        self.shown()
    }

    /// The home has it from now on. `saved` is what it was worth before.
    fn begin(&mut self, saved: Option<&Saved>, now: &Now) -> Done;

    /// It has other settings from now on, and goes on with what it is worth.
    fn change(&mut self, settings: &Settings, now: &Now) -> Done;

    /// Somebody calls `service`, with data that has been looked at.
    ///
    /// # Errors
    /// It cannot do that, for this reason. Nothing has changed then.
    fn serve(&mut self, service: &str, data: &Data, now: &Now) -> Result<Done, String>;

    /// The same for a script, which needs to know which run asks for it.
    fn serve_for(
        &mut self,
        _caller: Option<&Arc<Caller>>,
        service: &str,
        now: &Now,
    ) -> Result<Done, String> {
        self.serve(service, &Data::new(), now)
    }

    /// When it wants to be told the time.
    fn due(&self) -> Option<Due> {
        None
    }

    /// It is that time.
    fn ring(&mut self, _now: &Now) -> Done {
        Done::default()
    }

    /// The run `number` that it has asked for is `task`. Returns whether there
    /// still is such a run.
    fn started(&mut self, _number: u64, _task: AbortHandle) -> bool {
        false
    }

    /// The run `number` is over.
    fn ended(&mut self, _number: u64) -> Done {
        Done::default()
    }

    /// The home has it no more, and nothing of it goes on.
    fn end(&mut self) {}
}

/// A moment something waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// A length of time ends then. Whoever sets the clock forward does not
    /// make it shorter, as in Home Assistant (`async_track_point_in_utc_time`).
    After(OffsetDateTime),
    /// The clock shows it then, also when somebody has set it.
    At(OffsetDateTime),
}

/// Whether there is nothing in `data` but `names`.
pub fn only(data: &Data, names: &[&str]) -> Result<(), String> {
    let other = data.keys().find(|name| !names.contains(&name.as_str()));
    other.map_or(Ok(()), |name| Err(format!("does not take `{name}`")))
}

/// `name` in `data` as `read` takes it: `None` if it is not there.
pub fn given<T>(
    data: &Data,
    name: &str,
    kind: &str,
    read: impl FnOnce(&Value) -> Option<T>,
) -> Result<Option<T>, String> {
    data.get(name)
        .map(|value| read(value).ok_or_else(|| format!("takes {kind} for `{name}`, not {value}")))
        .transpose()
}

/// The same for something that has to be there.
pub fn needed<T>(
    data: &Data,
    name: &str,
    kind: &str,
    read: impl FnOnce(&Value) -> Option<T>,
) -> Result<T, String> {
    given(data, name, kind, read)?.ok_or_else(|| format!("needs {kind} for `{name}`"))
}

/// Attributes by name, with `editable`, which says that the settings are in a
/// file.
pub fn attributes<const N: usize>(pairs: [(&str, Value); N]) -> Attributes {
    let editable = ("editable".to_owned(), json!(false));
    pairs
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .chain([editable])
        .collect()
}

/// Data by name.
pub fn data<const N: usize>(pairs: [(&str, Value); N]) -> Data {
    pairs
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// The state of something that is worth nothing yet.
pub const UNKNOWN: &str = "unknown";
