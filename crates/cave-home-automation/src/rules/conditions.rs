// SPDX-License-Identifier: Apache-2.0
//! The conditions of a rule, of an option and of a step.

use crate::automation::Condition;
use crate::automation::conditions::ConditionStateValue;
use crate::state::valid_entity_id;

use super::cut;
use super::findings::{Findings, Read};
use super::nearest::nearest;
use super::problem::{NotYet, Part, ProblemKind};
use super::reader::{Reader, Shape, Spot};
use super::values::is_template;
use super::yaml::{Node, Value};

/// The kinds the engine can answer.
const KINDS: [&str; 9] = [
    "state",
    "numeric_state",
    "time",
    "sun",
    "zone",
    "template",
    "and",
    "or",
    "not",
];

/// The other general kinds of Home Assistant. The kinds with a dot
/// (`light.is_on`) belong to them as well.
const OTHER_KINDS: [&str; 2] = ["trigger", "device"];

/// `and:`, `or:` and `not:` stand for a condition by themselves.
pub(super) const SHORT: [&str; 3] = ["and", "or", "not"];

const NO_EFFECT: &[&str] = &["alias"];

const STATE: Shape = Shape {
    part: Part::Condition(Some("state")),
    fields: &["condition", "entity_id", "state", "match", "for", "enabled"],
    older: &[],
    no_effect: NO_EFFECT,
    not_yet: &[("attribute", NotYet::Attribute)],
};

const NUMERIC_STATE: Shape = Shape {
    part: Part::Condition(Some("numeric_state")),
    fields: &["condition", "entity_id", "above", "below", "enabled"],
    older: &[],
    no_effect: NO_EFFECT,
    not_yet: &[
        ("attribute", NotYet::Attribute),
        ("value_template", NotYet::CalculatedNumber),
    ],
};

const TIME: Shape = Shape {
    part: Part::Condition(Some("time")),
    fields: &["condition", "after", "before", "weekday", "enabled"],
    older: &[],
    no_effect: NO_EFFECT,
    not_yet: &[],
};

const TEMPLATE: Shape = Shape {
    part: Part::Condition(Some("template")),
    fields: &["condition", "value_template", "enabled"],
    older: &[],
    no_effect: NO_EFFECT,
    not_yet: &[],
};

/// `condition: and` and its `conditions`.
const LONG: Shape = Shape {
    part: Part::Condition(None),
    fields: &["condition", "conditions", "enabled"],
    older: &[],
    no_effect: NO_EFFECT,
    not_yet: &[],
};

/// `and:` with the conditions behind it, or a template or a list behind
/// `condition:`.
const BRIEF: Shape = Shape {
    part: Part::Condition(None),
    fields: &["condition", "and", "or", "not", "enabled"],
    older: &[],
    no_effect: NO_EFFECT,
    not_yet: &[],
};

/// Whether `node` is a condition where a step can stand as well.
pub(super) fn is_condition(node: &Node) -> bool {
    node.field("condition").is_some() || SHORT.iter().any(|short| node.field(short).is_some())
}

/// All of `conditions` in one.
pub(super) fn all_of(mut conditions: Vec<Condition>) -> Condition {
    if conditions.len() == 1 {
        if let Some(only) = conditions.pop() {
            return only;
        }
    }
    Condition::And { conditions }
}

impl Reader<'_> {
    /// The conditions in `spot`, perhaps none. Those that are turned off are
    /// left out.
    pub(super) fn conditions(&mut self, spot: Spot<'_>) -> Vec<Condition> {
        Self::items(spot)
            .iter()
            .filter_map(|item| self.condition(item))
            .collect()
    }

    /// The same where there has to be one.
    pub(super) fn some_conditions(&mut self, spot: Spot<'_>) -> Vec<Condition> {
        self.some_items(spot);
        self.conditions(spot)
    }

    /// One condition; `None` if it is turned off, or after a problem.
    pub(super) fn condition(&mut self, node: &Node) -> Option<Condition> {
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
        if !self.is_part(node, Part::Condition(None)) || self.is_off(node) {
            return None;
        }
        self.block(node).ok().flatten()
    }

    fn template_condition(&mut self, spot: Spot<'_>) -> Read<Condition> {
        let value_template = self.template(spot, "value_template")?;
        Ok(Condition::Template { value_template })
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
    fn block(&mut self, node: &Node) -> Read<Option<Condition>> {
        let Some(field) = node.field("condition") else {
            let short = SHORT
                .into_iter()
                .filter_map(|short| Some((short, node.field(short)?)))
                .min_by_key(|(_, field)| field.at);
            let Some((short, field)) = short else {
                let names: &[&str] = &["condition", "and", "or", "not"];
                self.no_kind(node, Part::Condition(None), "condition", names);
                return Ok(None);
            };
            self.brief(node, short);
            let conditions = self.some_conditions(field.into());
            return Ok(Some(combined(short, conditions)));
        };
        let spot = Spot::from(field);
        match &spot.node.value {
            Value::List(_) | Value::Fields(_) => {
                self.brief(node, "condition");
                return Ok(Some(all_of(self.some_conditions(spot))));
            }
            Value::Text { text, .. } if is_template(text) => {
                self.brief(node, "condition");
                return self.template_condition(spot).map(Some);
            }
            _ => {}
        }
        match self.word(spot)? {
            "state" => self.state_condition(node).map(Some),
            "numeric_state" => self.numeric_state_condition(node).map(Some),
            "time" => self.time_condition(node).map(Some),
            "sun" => self.sun_condition(node).map(Some),
            "zone" => self.zone_condition(node).map(Some),
            "template" => {
                let given = self.given(node, &TEMPLATE);
                let field = self.need(&given, "value_template")?;
                self.template_condition(field.into()).map(Some)
            }
            kind @ ("and" | "or" | "not") => {
                let given = self.given(node, &LONG);
                let field = self.need(&given, "conditions")?;
                Ok(Some(combined(kind, self.some_conditions(field.into()))))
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
    fn state_condition(&mut self, node: &Node) -> Read<Condition> {
        let given = self.given(node, &STATE);
        let entity_ids = self.need(&given, "entity_id");
        let entity_ids = entity_ids.and_then(|field| self.entity_ids(field.into()));
        let milliseconds = self.lasting(&given);
        if node.field("attribute").is_some() {
            // `state` is a value of the attribute then, of any kind.
            return Err(Findings::told_before());
        }
        let states = self.need(&given, "state");
        let states = states.and_then(|field| self.states_to_compare(field.into()));
        let any = given
            .get("match")
            .map_or(Ok(false), |field| self.is_any(field.into()));
        let (entity_ids, states, any) = (entity_ids?, states?, any?);
        let milliseconds = milliseconds?;
        self.spend(given.at, entity_ids.len().saturating_mul(states.len()))?;
        let state = match states.as_slice() {
            [only] => ConditionStateValue::Single(only.clone()),
            _ => ConditionStateValue::Many(states),
        };
        let conditions: Vec<Condition> = entity_ids
            .into_iter()
            .map(|entity_id| {
                let state = state.clone();
                if milliseconds == 0 {
                    Condition::State { entity_id, state }
                } else {
                    Condition::Lasting {
                        entity_id,
                        state,
                        milliseconds,
                    }
                }
            })
            .collect();
        Ok(if any && conditions.len() > 1 {
            Condition::Or { conditions }
        } else {
            all_of(conditions)
        })
    }

    /// The states of a condition. The id of a helper stands for the state of
    /// the helper there (`INPUT_ENTITY_ID` in `helpers/condition.py` of
    /// release 2026.5.2).
    fn states_to_compare(&mut self, spot: Spot<'_>) -> Read<Vec<String>> {
        let states = self.states(spot)?;
        let helpers = [
            "input_select.",
            "input_text.",
            "input_number.",
            "input_boolean.",
            "input_datetime.",
        ];
        for state in &states {
            let is_helper = helpers.iter().any(|helper| state.starts_with(helper));
            if is_helper && valid_entity_id(state) {
                let text = cut(state);
                let helper = NotYet::StateOfEntity { text };
                return Err(self.tell(spot.at, ProblemKind::NotYet(helper)));
            }
        }
        Ok(states)
    }

    fn is_any(&mut self, spot: Spot<'_>) -> Read<bool> {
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

    fn numeric_state_condition(&mut self, node: &Node) -> Read<Condition> {
        let given = self.given(node, &NUMERIC_STATE);
        let entity_ids = self.need(&given, "entity_id");
        let entity_ids = entity_ids.and_then(|field| self.entity_ids(field.into()));
        let limits = self.limits(&given);
        let (entity_ids, (above, below)) = (entity_ids?, limits?);
        let conditions = entity_ids
            .into_iter()
            .map(|entity_id| Condition::NumericState {
                entity_id,
                above,
                below,
            })
            .collect();
        Ok(all_of(conditions))
    }

    /// Some hours of the day, some days of the week, or both.
    fn time_condition(&mut self, node: &Node) -> Read<Condition> {
        let given = self.given(node, &TIME);
        self.need_one(&given, &["after", "before", "weekday"])?;
        let mut hour = |name| {
            let field = given.get(name);
            let hour = field.map(|field| self.time_of_day(field.into(), name));
            hour.transpose()
        };
        let (after, before) = (hour("after"), hour("before"));
        let weekday = given.get("weekday");
        let weekday = weekday.map(|field| self.weekdays(field.into()));
        let (after, before, weekday) = (after?, before?, weekday.transpose()?);
        let hours =
            (after.is_some() || before.is_some()).then_some(Condition::Time { after, before });
        let days = weekday.map(|weekday| Condition::Weekday { weekday });
        Ok(all_of(hours.into_iter().chain(days).collect()))
    }
}

/// `conditions` under `and`, `or` or `not`.
fn combined(kind: &str, conditions: Vec<Condition>) -> Condition {
    match kind {
        "or" => Condition::Or { conditions },
        "not" => Condition::Not { conditions },
        _ => Condition::And { conditions },
    }
}
