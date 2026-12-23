// SPDX-License-Identifier: Apache-2.0
//! The steps of a rule: actions, waits, and blocks with steps in them.

use serde_json::{Map, Value as Json};

use crate::automation::Action;
use crate::script::ChooseBranch;
use crate::state::valid_entity_id;

use super::conditions::{all_of, is_condition};
use super::findings::Read;
use super::problem::{Expected, NotYet, Part, ProblemKind};
use super::reader::{Given, Reader, Shape, Spot, only_once};
use super::values::{Scalar, is_hours_or_minutes, is_template, milliseconds, scalar, seconds};
use super::yaml::{Node, Value};
use super::{MAX_DEPTH, cut};

/// The fields that say what a step is, in the order in which Home Assistant
/// looks for them (`ACTIONS_MAP` in `helpers/config_validation.py` of release
/// 2026.5.2). A condition is a step as well.
const KINDS: &[&str] = &[
    "delay",
    "wait_template",
    "event",
    "device_id",
    "scene",
    "repeat",
    "choose",
    "wait_for_trigger",
    "variables",
    "if",
    "action",
    "service",
    "service_template",
    "stop",
    "parallel",
    "sequence",
    "set_conversation_response",
];

/// The kinds worth to be suggested for a step that has none.
const SUGGESTED: &[&str] = &[
    "action",
    "service",
    "delay",
    "choose",
    "if",
    "repeat",
    "sequence",
    "condition",
    "wait_for_trigger",
    "wait_template",
    "parallel",
    "variables",
    "scene",
    "event",
];

/// What an action can be aimed at.
const TARGETS: [&str; 2] = ["entity_id", "area_id"];

/// What it cannot be aimed at yet.
const OTHER_TARGETS: [&str; 4] = ["device_id", "floor_id", "label_id", "exclude"];

const CALL: Shape = Shape {
    part: Part::Step(Some("action")),
    fields: &[
        "action",
        "target",
        "data",
        "entity_id",
        "service_template",
        "data_template",
        "enabled",
        "continue_on_error",
    ],
    older: &[("service", "action")],
    no_effect: &["alias", "metadata"],
    not_yet: &[("response_variable", NotYet::Answer)],
};

const TARGET: Shape = Shape {
    part: Part::Target,
    fields: &TARGETS,
    older: &[],
    no_effect: &[],
    not_yet: &[
        ("device_id", NotYet::Target("device_id")),
        ("floor_id", NotYet::Target("floor_id")),
        ("label_id", NotYet::Target("label_id")),
        ("exclude", NotYet::Target("exclude")),
    ],
};

const DELAY: Shape = Shape {
    part: Part::Step(Some("delay")),
    fields: &["delay", "enabled", "continue_on_error"],
    older: &[],
    no_effect: &["alias"],
    not_yet: &[],
};

const DURATION: Shape = Shape {
    part: Part::Duration,
    fields: &["days", "hours", "minutes", "seconds", "milliseconds"],
    older: &[],
    no_effect: &[],
    not_yet: &[],
};

const CHOOSE: Shape = Shape {
    part: Part::Step(Some("choose")),
    fields: &["choose", "default", "enabled", "continue_on_error"],
    older: &[],
    no_effect: &["alias"],
    not_yet: &[],
};

const CHOICE: Shape = Shape {
    part: Part::Choice,
    fields: &["conditions", "sequence"],
    older: &[],
    no_effect: &["alias"],
    not_yet: &[],
};

const IF: Shape = Shape {
    part: Part::Step(Some("if")),
    fields: &["if", "then", "else", "enabled", "continue_on_error"],
    older: &[],
    no_effect: &["alias"],
    not_yet: &[],
};

const REPEAT_STEP: Shape = Shape {
    part: Part::Step(Some("repeat")),
    fields: &["repeat", "enabled", "continue_on_error"],
    older: &[],
    no_effect: &["alias"],
    not_yet: &[],
};

const REPEAT: Shape = Shape {
    part: Part::Step(Some("repeat")),
    fields: &["count", "sequence"],
    older: &[],
    no_effect: &[],
    not_yet: &[
        ("while", NotYet::Repeat("while")),
        ("until", NotYet::Repeat("until")),
        ("for_each", NotYet::Repeat("for_each")),
    ],
};

const WAIT: Shape = Shape {
    part: Part::Step(Some("wait_for_trigger")),
    fields: &[
        "wait_for_trigger",
        "timeout",
        "continue_on_timeout",
        "enabled",
        "continue_on_error",
    ],
    older: &[],
    no_effect: &["alias"],
    not_yet: &[],
};

const SEQUENCE: Shape = Shape {
    part: Part::Step(Some("sequence")),
    fields: &["sequence", "enabled", "continue_on_error"],
    older: &[],
    no_effect: &["alias", "metadata"],
    not_yet: &[],
};

impl Reader<'_> {
    /// The steps in `spot`, of which there has to be one.
    pub(super) fn some_steps(&mut self, spot: Spot<'_>, depth: usize) -> Vec<Action> {
        let items = self.some_items(spot);
        self.sequence(items, depth)
    }

    /// The steps in `spot`: an empty list is a block that does nothing, but a
    /// field without a value is one that is not finished.
    fn steps(&mut self, spot: Spot<'_>, depth: usize) -> Vec<Action> {
        if matches!(spot.node.value, Value::Nothing) {
            self.empty(spot);
        }
        self.sequence(Self::items(spot), depth)
    }

    /// Steps one after the other. Those that are turned off are left out.
    ///
    /// The engine has no step that ends the block it stands in, which is what
    /// a condition between the steps does. The rest of the block goes into an
    /// `if` instead, which comes to the same.
    fn sequence(&mut self, items: &[Node], depth: usize) -> Vec<Action> {
        let mut steps = Vec::new();
        for (index, item) in items.iter().enumerate() {
            if self.found.is_full() {
                break;
            }
            if depth > MAX_DEPTH {
                self.tell(item.at, ProblemKind::TooDeep);
                break;
            }
            if is_condition(item) {
                let Some(condition) = self.condition(item) else {
                    continue;
                };
                let then = self.sequence(&items[index + 1..], depth + 1);
                steps.push(Action::If {
                    condition,
                    then,
                    otherwise: Vec::new(),
                });
                break;
            }
            if self.is_part(item, Part::Step(None)) && !self.is_off(item) {
                // The problem is told, and the next step is read.
                let _ = self.step(item, depth, &mut steps);
            }
        }
        steps
    }

    fn step(&mut self, node: &Node, depth: usize, steps: &mut Vec<Action>) -> Read<()> {
        let kind = KINDS.iter().find_map(|kind| {
            let field = node.field(kind)?;
            Some((*kind, field))
        });
        let Some((kind, field)) = kind else {
            self.no_kind(node, Part::Step(None), "action", SUGGESTED);
            return Ok(());
        };
        match kind {
            "action" | "service" | "service_template" => steps.push(self.call(node)?),
            "delay" => {
                self.step_fields(node, &DELAY);
                let milliseconds = self.duration(field.into())?;
                steps.push(Action::Delay { milliseconds });
            }
            "choose" => {
                let given = self.step_fields(node, &CHOOSE);
                let choose = self.choices(field.into(), depth);
                let default = given.get("default").map(Spot::from);
                let default = default
                    .map_or_else(Vec::new, |spot| self.sequence(Self::items(spot), depth + 1));
                steps.push(Action::Choose { choose, default });
            }
            "if" => {
                let given = self.step_fields(node, &IF);
                let condition = all_of(self.some_conditions(field.into()));
                let then = self.need(&given, "then");
                let then = then.map(|field| self.steps(field.into(), depth + 1));
                let otherwise = given.get("else").map(Spot::from);
                let otherwise = otherwise
                    .map_or_else(Vec::new, |spot| self.sequence(Self::items(spot), depth + 1));
                steps.push(Action::If {
                    condition,
                    then: then?,
                    otherwise,
                });
            }
            "repeat" => {
                self.step_fields(node, &REPEAT_STEP);
                steps.push(self.repeat(field.into(), depth)?);
            }
            "wait_for_trigger" => steps.extend(self.wait(node, field.into())?),
            "sequence" => {
                self.step_fields(node, &SEQUENCE);
                steps.extend(self.steps(field.into(), depth + 1));
            }
            kind => {
                self.tell(field.at, ProblemKind::NotYet(NotYet::Step(kind)));
            }
        }
        Ok(())
    }

    /// The fields of a step, one that every step has among them.
    fn step_fields<'n>(&mut self, node: &'n Node, shape: &Shape) -> Given<'n> {
        let given = self.given(node, shape);
        if let Some(spot) = given.get("continue_on_error").map(Spot::from) {
            if self.yes_or_no(spot).unwrap_or(false) {
                self.tell(spot.at, ProblemKind::NotYet(NotYet::GoOnAfterError));
            }
        }
        given
    }

    fn call(&mut self, node: &Node) -> Read<Action> {
        let given = self.step_fields(node, &CALL);
        for name in ["service_template", "data_template"] {
            if let Some(field) = given.get(name) {
                let field = (name.to_owned(), field.at);
                let template = NotYet::Template { field: field.0 };
                self.tell(field.1, ProblemKind::NotYet(template));
            }
        }
        let name = if given.get("service_template").is_some() {
            Ok(Default::default())
        } else {
            self.need(&given, "action")
                .and_then(|field| self.action_name(field.into()))
        };
        let mut data = Map::new();
        let mut aims: Vec<Spot<'_>> = given.get("entity_id").map(Spot::from).into_iter().collect();
        if let Some(spot) = given.get("target").map(Spot::from) {
            aims.extend(self.target(spot));
        }
        if let Some(spot) = given.get("data").map(Spot::from) {
            aims.extend(self.data(spot, &mut data));
        }
        aims.sort_by_key(|aim| aim.at);
        for (index, aim) in aims.iter().enumerate() {
            let first = aims[..index].iter().find(|first| first.name == aim.name);
            if let Some(first) = first {
                let twice = ProblemKind::FieldTwice {
                    field: cut(aim.name),
                    first_line: first.at.line,
                };
                self.tell(aim.at, twice);
            } else if let Ok(aimed_at) = self.aim(*aim) {
                data.insert(aim.name.into(), aimed_at);
            }
        }
        let (domain, service) = name?;
        Ok(Action::Service {
            domain,
            service,
            data: Json::Object(data),
        })
    }

    /// `light.turn_on` as its two halves.
    fn action_name(&mut self, spot: Spot<'_>) -> Read<(String, String)> {
        let name = self.word(spot)?.to_ascii_lowercase();
        match name.split_once('.') {
            Some((domain, service)) if valid_entity_id(&name) => {
                Ok((domain.to_owned(), service.to_owned()))
            }
            _ => {
                let text = cut(&name);
                Err(self.tell(spot.at, ProblemKind::ActionName { text }))
            }
        }
    }

    /// The [`TARGETS`] in a target.
    fn target<'n>(&mut self, spot: Spot<'n>) -> Vec<Spot<'n>> {
        match &spot.node.value {
            Value::Nothing => Vec::new(),
            Value::Fields(_) => {
                let given = self.given(spot.node, &TARGET);
                let aims = TARGETS.iter().filter_map(|name| given.get(name));
                aims.map(Spot::from).collect()
            }
            _ => {
                self.wrong(spot, Expected::Fields);
                Vec::new()
            }
        }
    }

    /// The data of an action, without the [`TARGETS`] in it, which was the
    /// way to aim before there was `target`, and which are returned.
    fn data<'n>(&mut self, spot: Spot<'n>, data: &mut Map<String, Json>) -> Vec<Spot<'n>> {
        let mut aims = Vec::new();
        let fields = match &spot.node.value {
            Value::Fields(fields) => fields,
            Value::Nothing => return aims,
            _ => {
                self.wrong(spot, Expected::Fields);
                return aims;
            }
        };
        for field in fields {
            let other = OTHER_TARGETS.iter().find(|name| **name == field.name);
            if let Some(other) = other {
                self.tell(field.at, ProblemKind::NotYet(NotYet::Target(other)));
            } else if TARGETS.contains(&field.name.as_str()) {
                aims.push(field.into());
            } else if let Ok(value) = self.json(field.into()) {
                data.insert(field.name.clone(), value);
            }
        }
        aims
    }

    /// The entities or the rooms of an action in the form Home Assistant hands
    /// to it: a list of ids, or the word `all` or `none`.
    fn aim(&mut self, spot: Spot<'_>) -> Read<Json> {
        if let Value::Text { text, .. } = &spot.node.value {
            let word = text.trim().to_ascii_lowercase();
            if matches!(word.as_str(), "all" | "none") {
                return Ok(Json::String(word));
            }
        }
        if spot.name == "area_id" {
            let room = |reader: &mut Self, spot| reader.word(spot).map(str::to_owned);
            return Ok(only_once(self.one_or_more(spot, room)?).into());
        }
        self.entity_ids(spot).map(Json::from)
    }

    /// A value for an action or from an event, of the kind it is written as.
    pub(super) fn json(&mut self, spot: Spot<'_>) -> Read<Json> {
        match &spot.node.value {
            Value::Nothing => Ok(Json::Null),
            Value::Text { text, .. } if is_template(text) => Err(self.wrong(spot, Expected::Text)),
            Value::Text { text, plain } => match scalar(text) {
                _ if !plain => Ok(Json::String(text.clone())),
                Scalar::Text => Ok(Json::String(text.clone())),
                Scalar::Bool(value) => Ok(Json::Bool(value)),
                Scalar::Number(number) => Ok(Json::Number(number)),
                Scalar::Word(yes) => {
                    let text = text.clone();
                    Err(self.tell(spot.at, ProblemKind::WordOrYesNo { text, yes }))
                }
                Scalar::Unsure => {
                    let text = cut(text);
                    Err(self.tell(spot.at, ProblemKind::NumberOrText { text }))
                }
            },
            Value::List(items) => {
                let values: Vec<Read<Json>> = items
                    .iter()
                    .map(|item| self.json(spot.item(item)))
                    .collect();
                values
                    .into_iter()
                    .collect::<Read<Vec<Json>>>()
                    .map(Json::Array)
            }
            Value::Fields(fields) => {
                let values: Vec<Read<(String, Json)>> = fields
                    .iter()
                    .map(|field| Ok((field.name.clone(), self.json(field.into())?)))
                    .collect();
                values
                    .into_iter()
                    .collect::<Read<Map<String, Json>>>()
                    .map(Json::Object)
            }
            Value::Unusable => Err(self.wrong(spot, Expected::Text)),
        }
    }

    /// A duration in one of its forms
    /// (<https://www.home-assistant.io/docs/automation/durations/>).
    pub(super) fn duration(&mut self, spot: Spot<'_>) -> Read<u64> {
        let seconds = match &spot.node.value {
            Value::Text { text, plain } => {
                if *plain && is_hours_or_minutes(text) {
                    let text = cut(text);
                    return Err(self.tell(spot.at, ProblemKind::HoursOrMinutes { text }));
                }
                self.has_one_meaning(spot, text, *plain)?;
                seconds(text)
            }
            Value::Fields(fields) if !fields.is_empty() => {
                Some(self.seconds(spot, Expected::Duration)?)
            }
            _ => None,
        };
        let seconds = seconds.ok_or_else(|| self.wrong(spot, Expected::Duration))?;
        milliseconds(seconds).ok_or_else(|| self.tell(spot.at, ProblemKind::WaitTooLong))
    }

    /// The seconds of a duration that is a block of fields. Only an
    /// [`Expected::Offset`] can have a minus.
    pub(super) fn seconds(&mut self, spot: Spot<'_>, expected: Expected) -> Read<f64> {
        let given = self.given(spot.node, &DURATION);
        let mut seconds = 0.0;
        let mut told = None;
        for (name, length) in [
            ("days", 86_400.0),
            ("hours", 3_600.0),
            ("minutes", 60.0),
            ("seconds", 1.0),
            ("milliseconds", 0.001),
        ] {
            let Some(spot) = given.get(name).map(Spot::from) else {
                continue;
            };
            match self.number(spot) {
                Ok(count) if count >= 0.0 || expected == Expected::Offset => {
                    seconds = count.mul_add(length, seconds);
                }
                Ok(_) => told = Some(self.wrong(spot, expected)),
                Err(before) => told = Some(before),
            }
        }
        told.map_or(Ok(seconds), Err)
    }

    fn choices(&mut self, spot: Spot<'_>, depth: usize) -> Vec<ChooseBranch> {
        let mut choices = Vec::new();
        for item in self.some_items(spot) {
            if !self.is_part(item, Part::Choice) {
                continue;
            }
            let given = self.given(item, &CHOICE);
            let conditions = self.need(&given, "conditions").map(|field| {
                // `[]` is a choice that always fits; nothing at all is one
                // that is not finished.
                if matches!(field.value.value, Value::Nothing) {
                    self.empty(field.into());
                }
                self.conditions(field.into())
            });
            let sequence = self.need(&given, "sequence");
            let sequence = sequence.map(|field| self.steps(field.into(), depth + 1));
            if let (Ok(conditions), Ok(sequence)) = (conditions, sequence) {
                choices.push(ChooseBranch {
                    conditions,
                    sequence,
                });
            }
        }
        choices
    }

    fn repeat(&mut self, spot: Spot<'_>, depth: usize) -> Read<Action> {
        if !matches!(spot.node.value, Value::Fields(_)) {
            return Err(self.wrong(spot, Expected::Fields));
        }
        let given = self.given(spot.node, &REPEAT);
        let count = self.need(&given, "count");
        let count = count.and_then(|field| self.count(field.into()));
        let sequence = self.need(&given, "sequence");
        let sequence = sequence.map(|field| self.steps(field.into(), depth + 1));
        Ok(Action::Repeat {
            count: count?,
            sequence: sequence?,
        })
    }

    fn count(&mut self, spot: Spot<'_>) -> Read<u32> {
        if let Value::Text { text, plain } = &spot.node.value {
            self.has_one_meaning(spot, text, *plain)?;
            if let Ok(count) = text.trim().parse() {
                return Ok(count);
            }
        }
        Err(self.wrong(spot, Expected::WholeNumber))
    }

    /// A wait for one trigger; `None` if that is turned off. When the time is
    /// up the engine ends the run, so a wait with a `timeout` has to say
    /// that this is meant: Home Assistant goes on by default.
    fn wait(&mut self, node: &Node, spot: Spot<'_>) -> Read<Option<Action>> {
        let given = self.step_fields(node, &WAIT);
        let before = self.found.count();
        let mut triggers = Vec::new();
        self.triggers(spot, &mut triggers);
        if triggers.len() > 1 && self.found.count() == before {
            self.tell(spot.at, ProblemKind::NotYet(NotYet::SeveralWaits));
        }
        let timeout = given.get("timeout").map(Spot::from);
        let goes_on = given.get("continue_on_timeout").map(Spot::from);
        let ends = goes_on.is_some_and(|spot| self.yes_or_no(spot).is_ok_and(|on| !on));
        let timeout_ms = match (timeout, goes_on) {
            (Some(timeout), _) => {
                let duration = self.duration(timeout);
                if !ends {
                    self.tell(timeout.at, ProblemKind::NotYet(NotYet::GoOnAfterTimeout));
                }
                Some(duration?)
            }
            (None, Some(goes_on)) => {
                self.found
                    .note(given.part, "continue_on_timeout", goes_on.at.line);
                None
            }
            (None, None) => None,
        };
        Ok(triggers.pop().map(|trigger| Action::WaitForTrigger {
            trigger,
            timeout_ms,
        }))
    }
}
