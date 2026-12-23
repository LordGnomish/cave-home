// SPDX-License-Identifier: Apache-2.0
//! A rule with everything a person can write in one: its variables, how it
//! runs beside itself, triggers with a name, and steps with templates.
//!
//! The lists of an [`AutomationConfig`](super::AutomationConfig) say simple
//! rules and are the way to make one in a program. The reader of
//! `automations.yaml` makes a [`Plan`]. The engine knows only plans: a config
//! without one gets the plan that its lists say.
//!
//! A text with `{{ … }}`, `{% … %}` or `{# … #}` in it is a template, wherever
//! a [`Json`] value can have one.

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use super::conditions::Condition;
use super::triggers::Trigger;
use crate::clock::Weekday;
use crate::script::Action;

/// Names with their values, in the order in which they are asked: a value can
/// use those in front of it.
pub type Named = Vec<(String, Json)>;

/// Everything a rule says.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    /// Asked when the rule is started, before its conditions.
    pub variables: Named,
    /// Asked when its triggers begin to watch, without the states of the home.
    pub trigger_variables: Named,
    pub mode: Mode,
    /// How many runs there are at most, those that wait among them, in the
    /// modes that have more than one.
    pub max: Option<usize>,
    pub max_exceeded: Exceeded,
    pub triggers: Vec<PlannedTrigger>,
    pub conditions: Vec<Check>,
    pub steps: Vec<Step>,
}

impl Plan {
    /// The most runs of a rule that does not say (`DEFAULT_MAX`).
    pub const MAX: usize = 10;

    /// The plan that the lists of a simple rule say.
    #[must_use]
    pub fn of_lists(triggers: &[Trigger], conditions: &[Condition], actions: &[Action]) -> Self {
        let triggers = triggers.iter().enumerate().map(|(idx, trigger)| {
            let watched = Watched::from(trigger);
            PlannedTrigger::new(idx, watched)
        });
        Self {
            triggers: triggers.collect(),
            conditions: conditions.iter().cloned().map(Check::Simple).collect(),
            steps: actions.iter().map(Step::from).collect(),
            ..Self::default()
        }
    }

    /// How many runs of the rule there can be.
    #[must_use]
    pub fn most(&self) -> usize {
        match self.mode {
            Mode::Single | Mode::Restart => 1,
            Mode::Queued | Mode::Parallel => self.max.unwrap_or(Self::MAX),
        }
    }
}

/// What happens when a rule is started that is at work.
///
/// # Upstream: `homeassistant/helpers/script.py::SCRIPT_MODE_CHOICES`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Nothing.
    #[default]
    Single,
    /// What it does ends, and it begins again.
    Restart,
    /// It begins again when it is done.
    Queued,
    /// It begins once more beside itself.
    Parallel,
}

impl Mode {
    /// The word for it in a file.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Restart => "restart",
            Self::Queued => "queued",
            Self::Parallel => "parallel",
        }
    }
}

/// What the log says when a rule is not started because it is at work.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exceeded {
    Silent,
    Debug,
    Info,
    #[default]
    Warning,
    Error,
}

/// A time that something takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Length {
    Milliseconds(u64),
    /// With a template in it, asked when it is needed.
    Asked(Json),
}

/// A trigger, and what stands around it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedTrigger {
    /// The name a person has given it.
    #[serde(default)]
    pub id: Option<String>,
    /// Its place in the list, counted from 0. Without a name this is its id.
    pub idx: usize,
    #[serde(default)]
    pub alias: Option<String>,
    /// Asked when it fires.
    #[serde(default)]
    pub variables: Named,
    /// A template that says whether it watches at all.
    #[serde(default)]
    pub enabled: Option<String>,
    pub watched: Watched,
}

impl PlannedTrigger {
    #[must_use]
    pub const fn new(idx: usize, watched: Watched) -> Self {
        Self {
            id: None,
            idx,
            alias: None,
            variables: Vec::new(),
            enabled: None,
            watched,
        }
    }
}

/// The states on one side of a change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// The rule does not say. If it says nothing about both sides, a change of
    /// an attribute counts as well.
    #[default]
    Unsaid,
    /// Any state, as long as it is another one.
    Any,
    OneOf(Vec<Json>),
    NoneOf(Vec<Json>),
}

/// A limit for a number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Limit {
    Number(f64),
    /// The state of this entity.
    Entity(String),
}

/// A time of day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum At {
    /// `07:30`, or a template that gives that or the id of an entity.
    Text(String),
    /// The time an entity says, and so many milliseconds later or earlier.
    Entity { entity_id: String, offset: i64 },
}

/// What a trigger waits for.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "platform", rename_all = "snake_case")]
pub enum Watched {
    State {
        entity_ids: Vec<String>,
        attribute: Option<String>,
        from: Side,
        to: Side,
        lasting: Option<Length>,
    },
    NumericState {
        entity_ids: Vec<String>,
        attribute: Option<String>,
        above: Option<Limit>,
        below: Option<Limit>,
        value_template: Option<String>,
        lasting: Option<Length>,
    },
    Template {
        value_template: String,
        lasting: Option<Length>,
    },
    Time {
        at: Vec<At>,
        /// On these days, or on all if there is none.
        weekday: Vec<Weekday>,
    },
    TimePattern {
        hours: Option<String>,
        minutes: Option<String>,
        seconds: Option<String>,
    },
    Event {
        event_types: Vec<String>,
        event_data: Option<Json>,
        context: Option<Json>,
    },
    /// Somebody comes into a zone.
    Zone {
        entity_ids: Vec<String>,
        zone: String,
        /// Whether they go out of it instead.
        is_left: bool,
    },
    Homeassistant {
        /// Whether it is the stop of the home, and not its start.
        is_stop: bool,
    },
    /// An event in a calendar begins or ends.
    Calendar {
        /// The name of the trigger, for `trigger.platform`.
        name: String,
        aim: Aim,
        /// Whether it is the end of the event, and not its start.
        is_end: bool,
        /// So many milliseconds later, or earlier if this is negative.
        offset: i64,
    },
    /// The triggers of a domain: `light.turned_on`.
    Entities(EntityWatch),
}

/// Some entities, of which one comes into a state or leaves it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityWatch {
    /// The name of the trigger, for `trigger.platform`.
    pub name: String,
    pub aim: Aim,
    pub change: Change,
    pub which: Which,
    pub lasting: Option<Length>,
}

/// The entities a trigger or a condition of a domain is about.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Aim {
    pub entity_ids: Vec<String>,
    pub device_ids: Vec<String>,
    pub area_ids: Vec<String>,
    /// Only those of these domains, with the attribute to look at instead of
    /// the state and the class that counts.
    pub kinds: Vec<Kind>,
}

/// A kind of entities, and what to look at.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Kind {
    pub domain: String,
    pub device_class: Option<String>,
    pub attribute: Option<String>,
}

/// A change that a trigger of a domain waits for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// From something else to one of these.
    To(Vec<Json>),
    /// From one of these to one of those.
    Between { from: Vec<Json>, to: Vec<Json> },
    /// From this to something else.
    From(Json),
}

/// Which of several entities counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Which {
    #[default]
    Any,
    First,
    Last,
}

/// A condition.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    Simple(Condition),
    State {
        entity_ids: Vec<String>,
        attribute: Option<String>,
        /// The id of a helper stands for its state.
        states: Vec<Json>,
        lasting: Option<Length>,
        /// Whether one of the entities is enough.
        any: bool,
    },
    NumericState {
        entity_ids: Vec<String>,
        attribute: Option<String>,
        above: Option<Limit>,
        below: Option<Limit>,
        value_template: Option<String>,
    },
    /// Between two times, each a time of day or the id of an entity that says
    /// one.
    Time {
        after: Option<String>,
        before: Option<String>,
    },
    /// One of these triggers has started the rule.
    Trigger(Vec<String>),
    /// All or one of some entities are in one of these states, for so long.
    Entities {
        aim: Aim,
        states: Vec<Json>,
        any: bool,
        lasting: Option<Length>,
    },
    And(Vec<Self>),
    Or(Vec<Self>),
    Not(Vec<Self>),
    /// It counts only if the template says so.
    Enabled {
        enabled: String,
        check: Box<Self>,
    },
}

/// A step.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub kind: StepKind,
    /// A template that says whether it is done at all.
    #[serde(default)]
    pub enabled: Option<String>,
    /// Whether the rule goes on when it fails.
    #[serde(default)]
    pub goes_on: bool,
}

impl From<StepKind> for Step {
    fn from(kind: StepKind) -> Self {
        Self {
            kind,
            enabled: None,
            goes_on: false,
        }
    }
}

/// What a step does.
///
/// # Upstream: `homeassistant/helpers/script.py` (`_async_step_*`)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    /// Calls an action.
    Call {
        /// `light.turn_on`, or a template that gives such a name.
        action: String,
        /// The entities, rooms and devices it is for.
        target: Json,
        data: Json,
        /// The variable that gets its answer.
        response_variable: Option<String>,
    },
    /// The scene of the engine itself, which only writes states.
    Scene(String),
    Delay(Length),
    WaitTemplate {
        template: String,
        timeout: Option<Length>,
        /// Whether the rule goes on when the time is up.
        goes_on: bool,
    },
    WaitForTrigger {
        triggers: Vec<PlannedTrigger>,
        timeout: Option<Length>,
        goes_on: bool,
    },
    Repeat {
        rounds: Rounds,
        steps: Vec<Step>,
    },
    Choose {
        options: Vec<Choice>,
        default: Vec<Step>,
    },
    If {
        conditions: Vec<Check>,
        then: Vec<Step>,
        otherwise: Vec<Step>,
    },
    Parallel(Vec<Vec<Step>>),
    Sequence(Vec<Step>),
    Variables(Named),
    Event {
        event_type: String,
        data: Json,
    },
    Stop {
        reason: String,
        is_error: bool,
    },
    /// The block it stands in ends here if this is not met.
    Check(Check),
}

/// An option of [`StepKind::Choose`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Choice {
    pub conditions: Vec<Check>,
    pub steps: Vec<Step>,
}

/// How often steps are repeated.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rounds {
    /// A number, or a template that gives one.
    Count(Json),
    /// As long as all of these are met.
    While(Vec<Check>),
    /// Until all of these are met.
    Until(Vec<Check>),
    /// Once for each of these.
    ForEach(Json),
}

impl Check {
    /// The simple conditions somewhere in this one.
    pub(crate) fn simple_parts(&self) -> Vec<Condition> {
        match self {
            Self::Simple(condition) => vec![condition.clone()],
            Self::Enabled { check, .. } => check.simple_parts(),
            Self::And(checks) | Self::Or(checks) | Self::Not(checks) => {
                checks.iter().flat_map(Self::simple_parts).collect()
            }
            _ => Vec::new(),
        }
    }
}

impl From<&Trigger> for Watched {
    fn from(trigger: &Trigger) -> Self {
        let side = |state: &Option<String>| {
            let state = state.as_ref();
            state.map_or(Side::Unsaid, |state| Side::OneOf(vec![json!(state)]))
        };
        match trigger {
            Trigger::State {
                entity_id,
                from,
                to,
            } => Self::State {
                entity_ids: vec![entity_id.clone()],
                attribute: None,
                from: side(from),
                to: side(to),
                lasting: None,
            },
            Trigger::NumericState {
                entity_id,
                above,
                below,
            } => Self::NumericState {
                entity_ids: vec![entity_id.clone()],
                attribute: None,
                above: above.map(Limit::Number),
                below: below.map(Limit::Number),
                value_template: None,
                lasting: None,
            },
            Trigger::Template { value_template } => Self::Template {
                value_template: value_template.clone(),
                lasting: None,
            },
            Trigger::Time { at } => Self::Time {
                at: vec![At::Text(at.clone())],
                weekday: Vec::new(),
            },
            Trigger::Weekly { at, weekday } => Self::Time {
                at: vec![At::Text(at.clone())],
                weekday: weekday.clone(),
            },
            Trigger::TimePattern {
                hours,
                minutes,
                seconds,
            } => Self::TimePattern {
                hours: hours.clone(),
                minutes: minutes.clone(),
                seconds: seconds.clone(),
            },
            Trigger::Event {
                event_type,
                event_data,
            } => Self::Event {
                event_types: vec![event_type.clone()],
                event_data: event_data.clone(),
                context: None,
            },
            Trigger::Homeassistant { event } => Self::Homeassistant {
                is_stop: event == "shutdown",
            },
            Trigger::Lasting {
                trigger,
                milliseconds,
            } => Self::from(&**trigger).that_lasts(Length::Milliseconds(*milliseconds)),
        }
    }
}

impl Watched {
    /// The same once it has lasted for `length`. What cannot last stays as it
    /// is; [`Trigger`] says why that is refused.
    fn that_lasts(mut self, length: Length) -> Self {
        match &mut self {
            Self::State { lasting, .. }
            | Self::NumericState { lasting, .. }
            | Self::Template { lasting, .. } => *lasting = Some(length),
            _ => {}
        }
        self
    }
}

impl From<&Action> for Step {
    fn from(action: &Action) -> Self {
        let all = |actions: &[Action]| actions.iter().map(Self::from).collect::<Vec<_>>();
        let simple = |conditions: &[Condition]| {
            let conditions = conditions.iter().cloned();
            conditions.map(Check::Simple).collect::<Vec<_>>()
        };
        Self::from(match action {
            Action::Service {
                domain,
                service,
                data,
            } => StepKind::Call {
                action: format!("{domain}.{service}"),
                target: Json::Null,
                data: data.clone(),
                response_variable: None,
            },
            Action::Scene { scene_id } => StepKind::Scene(scene_id.clone()),
            Action::Delay { milliseconds } => StepKind::Delay(Length::Milliseconds(*milliseconds)),
            Action::WaitForTrigger {
                trigger,
                timeout_ms,
            } => StepKind::WaitForTrigger {
                triggers: vec![PlannedTrigger::new(0, Watched::from(trigger))],
                timeout: timeout_ms.map(Length::Milliseconds),
                goes_on: false,
            },
            Action::Repeat { count, sequence } => StepKind::Repeat {
                rounds: Rounds::Count(json!(count)),
                steps: all(sequence),
            },
            Action::Choose { choose, default } => StepKind::Choose {
                options: choose
                    .iter()
                    .map(|option| Choice {
                        conditions: simple(&option.conditions),
                        steps: all(&option.sequence),
                    })
                    .collect(),
                default: all(default),
            },
            Action::If {
                condition,
                then,
                otherwise,
            } => StepKind::If {
                conditions: simple(std::slice::from_ref(condition)),
                then: all(then),
                otherwise: all(otherwise),
            },
        })
    }
}
