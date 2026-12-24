// SPDX-License-Identifier: Apache-2.0
//! The conditions of a rule, of an option and of a step.

use serde_json::Value as Json;

use crate::automation::Condition;
use crate::automation::plan::Check;
use crate::state::valid_entity_id;

use super::cut;
use super::domains;
use super::findings::Read;
use super::nearest::nearest;
use super::problem::{Expected, NotYet, Part, ProblemKind};
use super::reader::{Asked, Given, Reader, Shape, Spot};
use super::triggers::is_of;
use super::values::is_template;
use super::yaml::{Node, Value};

/// The kinds the engine can answer.
const KINDS: [&str; 10] = [
    "state",
    "numeric_state",
    "time",
    "sun",
    "zone",
    "template",
    "trigger",
    "and",
    "or",
    "not",
];

/// The other general kinds of Home Assistant. Those with a dot are in
/// [`domains`].
const OTHER_KINDS: [&str; 1] = ["device"];

/// `and:`, `or:` and `not:` stand for a condition by themselves.
pub(super) const SHORT: [&str; 3] = ["and", "or", "not"];

/// The domains of entities that say a time for a condition.
const WITH_TIMES: [&str; 3] = ["input_datetime", "time", "sensor"];

const NO_EFFECT: &[&str] = &["alias", "note"];

const STATE: Shape = Shape {
    part: Part::Condition(Some("state")),
    fields: &[
        "condition",
        "entity_id",
        "state",
        "match",
        "for",
        "attribute",
        "enabled",
    ],
    older: &[],
    no_effect: NO_EFFECT,
    not_yet: &[],
};

const NUMERIC_STATE: Shape = Shape {
    part: Part::Condition(Some("numeric_state")),
    fields: &[
        "condition",
        "entity_id",
        "above",
        "below",
        "attribute",
        "value_template",
        "enabled",
    ],
    ..STATE
};

const TIME: Shape = Shape {
    part: Part::Condition(Some("time")),
    fields: &["condition", "after", "before", "weekday", "enabled"],
    ..STATE
};

const TEMPLATE: Shape = Shape {
    part: Part::Condition(Some("template")),
    fields: &["condition", "value_template", "enabled"],
    ..STATE
};

const TRIGGER: Shape = Shape {
    part: Part::Condition(Some("trigger")),
    fields: &["condition", "id", "enabled"],
    ..STATE
};

/// `condition: and` and its `conditions`.
const LONG: Shape = Shape {
    part: Part::Condition(None),
    fields: &["condition", "conditions", "enabled"],
    ..STATE
};

/// `and:` with the conditions behind it, or a template or a list behind
/// `condition:`.
const BRIEF: Shape = Shape {
    part: Part::Condition(None),
    fields: &["condition", "and", "or", "not", "enabled"],
    ..STATE
};

/// Whether `text` is the id of a helper, whose state counts then
/// (`INPUT_ENTITY_ID`).
fn is_helper(text: &str) -> bool {
    let kind = text
        .split_once('.')
        .and_then(|(kind, _)| kind.strip_prefix("input_"));
    let kinds = ["select", "text", "number", "boolean", "datetime"];
    valid_entity_id(text) && kind.is_some_and(|kind| kinds.contains(&kind))
}

/// Whether `node` is a condition where a step can stand as well.
pub(super) fn is_condition(node: &Node) -> bool {
    node.field("condition").is_some() || SHORT.iter().any(|short| node.field(short).is_some())
}

/// All of `checks` in one.
pub(super) fn all_of(mut checks: Vec<Check>) -> Check {
    if checks.len() == 1 {
        if let Some(only) = checks.pop() {
            return only;
        }
    }
    Check::And(checks)
}

impl Reader<'_> {
    /// The conditions in `spot`, perhaps none. Those that are turned off are
    /// left out.
    pub(super) fn conditions(&mut self, spot: Spot<'_>) -> Vec<Check> {
        Self::items(spot)
            .iter()
            .filter_map(|item| self.condition(item))
            .collect()
    }

    /// The same where there has to be one.
    pub(super) fn some_conditions(&mut self, spot: Spot<'_>) -> Vec<Check> {
        self.some_items(spot);
        self.conditions(spot)
    }

    /// One condition; `None` if it is turned off, or after a problem.
    pub(super) fn condition(&mut self, node: &Node) -> Option<Check> {
        if let Value::Text { text, .. } = &node.value {
            if is_template(text) {
                let spot = Spot {
                    name: "condition",
                    at: node.at,
                    node,
                };
                return self.template_condition(spot).ok();
            }
        }
        if !self.counts(node) {
            return None;
        }
        let enabled = node
            .field("enabled")
            .map(|field| self.enabled_in(field.into(), Asked::Before));
        let check = self.block(node).ok()?;
        Some(match enabled.transpose().ok()?.flatten() {
            Some(enabled) => Check::Enabled {
                enabled,
                check: Box::new(check),
            },
            None => check,
        })
    }

    /// Whether `node` is a condition that is not turned off.
    pub(super) fn counts(&mut self, node: &Node) -> bool {
        self.is_part(node, Part::Condition(None)) && !self.is_off(node)
    }

    fn template_condition(&mut self, spot: Spot<'_>) -> Read<Check> {
        let value_template = self.template(spot, "value_template", Asked::InRun)?;
        Ok(Check::Simple(Condition::Template { value_template }))
    }

    /// The fields of a condition in its short form, of which `first` says what
    /// it is. Another such field in the same block is a second condition, for
    /// which a dash is missing: it is told, and what is wrong in it as well.
    fn brief(&mut self, node: &Node, first: &'static str) {
        self.given(node, &BRIEF);
        for second in SHORT {
            if let Some(field) = node.field(second).filter(|_| second != first) {
                self.tell(field.at, ProblemKind::SecondCondition { first, second });
                self.some_conditions(field.into());
            }
        }
    }

    /// A condition that is a block of fields.
    pub(super) fn block(&mut self, node: &Node) -> Read<Check> {
        let Some(field) = node.field("condition") else {
            let short = SHORT
                .into_iter()
                .filter_map(|short| Some((short, node.field(short)?)))
                .min_by_key(|(_, field)| field.at);
            let Some((short, field)) = short else {
                let names: &[&str] = &["condition", "and", "or", "not"];
                return Err(self.no_kind(node, Part::Condition(None), "condition", names));
            };
            self.brief(node, short);
            let conditions = self.some_conditions(field.into());
            return Ok(combined(short, conditions));
        };
        let spot = Spot::from(field);
        match &spot.node.value {
            Value::List(_) | Value::Fields(_) => {
                self.brief(node, "condition");
                return Ok(all_of(self.some_conditions(spot)));
            }
            Value::Text { text, .. } if is_template(text) => {
                self.brief(node, "condition");
                return self.template_condition(spot);
            }
            _ => {}
        }
        match self.word(spot)? {
            "state" => self.state_condition(node),
            "numeric_state" => self.numeric_state_condition(node),
            "time" => self.time_condition(node),
            "sun" => self.sun_condition(node).map(Check::Simple),
            "zone" => self.zone_condition(node).map(all_of),
            "template" => {
                let given = self.given(node, &TEMPLATE);
                let field = self.need(&given, "value_template")?;
                self.template_condition(field.into())
            }
            "trigger" => {
                let given = self.given(node, &TRIGGER);
                let field = self.need(&given, "id")?;
                let ids = self.one_or_more(field.into(), |reader, spot| {
                    reader.word(spot).map(str::to_owned)
                })?;
                Ok(Check::Trigger(ids))
            }
            kind @ ("and" | "or" | "not") => {
                let given = self.given(node, &LONG);
                let field = self.need(&given, "conditions")?;
                Ok(combined(kind, self.some_conditions(field.into())))
            }
            kind if domains::condition(kind).is_some() => {
                let given = self.given(node, &domains::CONDITION);
                self.domain_condition(&given)
            }
            kind if OTHER_KINDS.contains(&kind) || valid_entity_id(kind) => {
                let kind = NotYet::Condition(cut(kind));
                Err(self.tell(spot.at, ProblemKind::NotYet(kind)))
            }
            kind => {
                let problem = ProblemKind::WrongWord {
                    field: "condition",
                    word: cut(kind),
                    words: &KINDS,
                    nearest: nearest(kind, KINDS.into_iter().chain(OTHER_KINDS)),
                };
                Err(self.tell(spot.at, problem))
            }
        }
    }

    /// Entities in a state, or in one of several states. Of several entities
    /// all have to be (`match: all`), or one (`match: any`).
    fn state_condition(&mut self, node: &Node) -> Read<Check> {
        let given = self.given(node, &STATE);
        let entity_ids = self.need(&given, "entity_id");
        let entity_ids = entity_ids.and_then(|field| self.entity_ids(field.into()));
        let lasting = self.lasting(&given);
        let attribute = given.get("attribute").map(|field| self.word(field.into()));
        let attribute = attribute.transpose()?.map(str::to_owned);
        let states = self.need(&given, "state").and_then(|field| {
            if attribute.is_some() {
                self.one_or_more(field.into(), |reader, spot| reader.json(spot, Asked::Never))
            } else {
                let states = self.states(field.into())?;
                Ok(states.into_iter().map(Json::from).collect())
            }
        });
        let any = given
            .get("match")
            .map_or(Ok(false), |field| self.is_any(field.into()));
        let (entity_ids, states, any) = (entity_ids?, states?, any?);
        if let Some(field) = given.get("for") {
            // Nobody knows since when an attribute is so, or since when both
            // entities say the same.
            let is_of_another = |state: &Json| state.as_str().is_some_and(is_helper);
            if attribute.is_some() {
                let (first, second) = ("attribute", "for");
                return Err(self.tell(field.at, ProblemKind::Both { first, second }));
            }
            if states.iter().any(is_of_another) {
                return Err(self.tell(field.at, ProblemKind::SinceWhen));
            }
        }
        self.spend(given.at, entity_ids.len().saturating_mul(states.len()))?;
        Ok(Check::State {
            entity_ids,
            attribute,
            states,
            lasting: lasting?,
            any,
        })
    }

    pub(super) fn is_any(&mut self, spot: Spot<'_>) -> Read<bool> {
        const WORDS: [&str; 2] = ["all", "any"];
        match self.word(spot)?.to_ascii_lowercase().as_str() {
            "all" => Ok(false),
            "any" => Ok(true),
            word => {
                let problem = ProblemKind::WrongWord {
                    field: "match",
                    word: cut(word),
                    words: &WORDS,
                    nearest: nearest(word, WORDS),
                };
                Err(self.tell(spot.at, problem))
            }
        }
    }

    fn numeric_state_condition(&mut self, node: &Node) -> Read<Check> {
        let given = self.given(node, &NUMERIC_STATE);
        let entity_ids = self.need(&given, "entity_id");
        let entity_ids = entity_ids.and_then(|field| self.entity_ids(field.into()));
        let limits = self.limits(&given);
        let measured = self.measured(&given);
        let (entity_ids, (above, below)) = (entity_ids?, limits?);
        let (attribute, value_template) = measured?;
        Ok(Check::NumericState {
            entity_ids,
            attribute,
            above,
            below,
            value_template,
        })
    }

    /// Some hours of the day, some days of the week, or both.
    fn time_condition(&mut self, node: &Node) -> Read<Check> {
        let given = self.given(node, &TIME);
        self.need_one(&given, &["after", "before", "weekday"])?;
        let (after, before) = (self.bound(&given, "after"), self.bound(&given, "before"));
        let weekday = given.get("weekday");
        let weekday = weekday.map(|field| self.weekdays(field.into()));
        let (after, before, weekday) = (after?, before?, weekday.transpose()?);
        let is_entity = |bound: &Option<String>| bound.as_ref().is_some_and(|b| b.contains('.'));
        let hours = (after.is_some() || before.is_some()).then(|| {
            if is_entity(&after) || is_entity(&before) {
                Check::Time { after, before }
            } else {
                Check::Simple(Condition::Time { after, before })
            }
        });
        let days = weekday.map(|weekday| Check::Simple(Condition::Weekday { weekday }));
        Ok(all_of(hours.into_iter().chain(days).collect()))
    }

    /// A time of day or an entity that says one.
    fn bound(&mut self, given: &Given<'_>, name: &'static str) -> Read<Option<String>> {
        let Some(spot) = given.get(name).map(Spot::from) else {
            return Ok(None);
        };
        match &spot.node.value {
            Value::Text { text, .. } if is_of(text, &WITH_TIMES) => {
                Ok(Some(text.trim().to_ascii_lowercase()))
            }
            Value::Fields(_) => Err(self.wrong(spot, Expected::TimeOfDay)),
            _ => self.time_of_day(spot, name).map(Some),
        }
    }
}

/// `checks` under `and`, `or` or `not`.
fn combined(kind: &str, checks: Vec<Check>) -> Check {
    match kind {
        "or" => Check::Or(checks),
        "not" => Check::Not(checks),
        _ => Check::And(checks),
    }
}
