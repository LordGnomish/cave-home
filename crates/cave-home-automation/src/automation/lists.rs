// SPDX-License-Identifier: Apache-2.0
//! The simple parts of a [`Plan`] as the lists of an
//! [`AutomationConfig`](super::AutomationConfig): for a rule that is simple
//! from end to end, and for whoever looks through a rule for the entities and
//! actions it names. What a list has no word for is left out of it.

use serde_json::{Value as Json, json};

use super::conditions::{Condition, ConditionStateValue};
use super::places::zone_event;
use super::plan::{
    At, Check, Choice, Length, Limit, Plan, PlannedTrigger, Rounds, Side, Step, StepKind, Watched,
};
use super::triggers::Trigger;
use crate::clock::Weekday;
use crate::script::{Action, ChooseBranch};
use crate::template::value::is_template;

/// How many conditions between steps are blocks inside one another.
const DEEPEST: usize = 32;

impl Plan {
    /// The same with every condition said the simple way that can be.
    pub(crate) fn simplified(mut self) -> Self {
        simplify(&mut self.conditions);
        simplify_steps(&mut self.steps);
        self
    }

    /// Whether the two say the same in the same words.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        let (a, b) = (serde_json::to_value(self), serde_json::to_value(other));
        matches!((a, b), (Ok(a), Ok(b)) if a == b)
    }

    /// The steps as a list, for whoever runs a [`Script`](crate::Script).
    /// `None` if a list says less than they do: it would leave out a condition,
    /// say, and do what stands behind it all the same.
    #[must_use]
    pub fn whole_steps(&self) -> Option<Vec<Action>> {
        are_whole(&self.steps, 0).then(|| actions(&self.steps, 0))
    }

    /// The simple parts.
    pub(crate) fn lists(&self) -> (Vec<Trigger>, Vec<Condition>, Vec<Action>) {
        (
            self.triggers.iter().flat_map(triggers).collect(),
            self.conditions.iter().filter_map(simple).collect(),
            actions(&self.steps, 0),
        )
    }
}

fn simplify(checks: &mut [Check]) {
    for check in checks {
        if let Some(condition) = simple(check) {
            *check = Check::Simple(condition);
        } else if let Check::And(inside) | Check::Or(inside) | Check::Not(inside) = check {
            simplify(inside);
        }
    }
}

fn simplify_steps(steps: &mut [Step]) {
    for step in steps {
        match &mut step.kind {
            StepKind::Repeat { rounds, steps } => {
                if let Rounds::While(checks) | Rounds::Until(checks) = rounds {
                    simplify(checks);
                }
                simplify_steps(steps);
            }
            StepKind::Choose { options, default } => {
                for option in options {
                    simplify(&mut option.conditions);
                    simplify_steps(&mut option.steps);
                }
                simplify_steps(default);
            }
            StepKind::If {
                conditions,
                then,
                otherwise,
            } => {
                simplify(conditions);
                if conditions.len() != 1 {
                    let all: Option<Vec<Condition>> = conditions.iter().map(simple).collect();
                    if let Some(conditions_of) = all {
                        let and = Condition::And {
                            conditions: conditions_of,
                        };
                        *conditions = vec![Check::Simple(and)];
                    }
                }
                simplify_steps(then);
                simplify_steps(otherwise);
            }
            StepKind::Parallel(branches) => {
                for steps in branches {
                    simplify_steps(steps);
                }
            }
            StepKind::Sequence(steps) => simplify_steps(steps),
            StepKind::Check(check) => simplify(std::slice::from_mut(check)),
            _ => {}
        }
    }
}

/// `check` as a condition of a list, if all of it is simple.
fn simple(check: &Check) -> Option<Condition> {
    let all = |checks: &[Check]| checks.iter().map(simple).collect::<Option<Vec<_>>>();
    Some(match check {
        Check::Simple(condition) => condition.clone(),
        Check::State {
            entity_ids,
            attribute: None,
            states,
            lasting,
            any,
        } => {
            let states: Vec<String> = states
                .iter()
                .map(|state| state.as_str().map(str::to_owned))
                .collect::<Option<_>>()?;
            if states.iter().any(|state| super::checks::is_helper(state)) {
                return None;
            }
            let state = match states.as_slice() {
                [only] => ConditionStateValue::Single(only.clone()),
                _ => ConditionStateValue::Many(states),
            };
            let milliseconds = match lasting {
                None => 0,
                Some(Length::Milliseconds(milliseconds)) => *milliseconds,
                Some(Length::Asked(_)) => return None,
            };
            let of = |entity_id: &String| {
                let (entity_id, state) = (entity_id.clone(), state.clone());
                if milliseconds == 0 {
                    Condition::State { entity_id, state }
                } else {
                    Condition::Lasting {
                        entity_id,
                        state,
                        milliseconds,
                    }
                }
            };
            together(entity_ids.iter().map(of).collect(), *any)
        }
        Check::NumericState {
            entity_ids,
            attribute: None,
            above,
            below,
            value_template: None,
        } => {
            let (above, below) = numbers(above.as_ref(), below.as_ref())?;
            let of = |entity_id: &String| Condition::NumericState {
                entity_id: entity_id.clone(),
                above,
                below,
            };
            together(entity_ids.iter().map(of).collect(), false)
        }
        Check::And(checks) => Condition::And {
            conditions: all(checks)?,
        },
        Check::Or(checks) => Condition::Or {
            conditions: all(checks)?,
        },
        Check::Not(checks) => Condition::Not {
            conditions: all(checks)?,
        },
        _ => return None,
    })
}

/// `conditions` in one, of which all have to be met or `any`.
fn together(mut conditions: Vec<Condition>, any: bool) -> Condition {
    if conditions.len() == 1 {
        if let Some(only) = conditions.pop() {
            return only;
        }
    }
    if any {
        Condition::Or { conditions }
    } else {
        Condition::And { conditions }
    }
}

/// The two limits as numbers, `None` if one of them is something else.
fn numbers(above: Option<&Limit>, below: Option<&Limit>) -> Option<(Option<f64>, Option<f64>)> {
    let number = |limit: Option<&Limit>| match limit {
        Some(Limit::Number(number)) => Some(*number),
        _ => None,
    };
    let is_simple = |limit: Option<&Limit>| !matches!(limit, Some(Limit::Entity(_)));
    (is_simple(above) && is_simple(below)).then(|| (number(above), number(below)))
}

/// The states of a side, `None` alone for all of them.
fn sides(side: &Side) -> Option<Vec<Option<String>>> {
    match side {
        Side::Unsaid => Some(vec![None]),
        Side::OneOf(states) => {
            let states = states.iter().map(|state| state.as_str().map(str::to_owned));
            states.map(|state| state.map(Some)).collect()
        }
        Side::Any | Side::NoneOf(_) => None,
    }
}

/// One simple trigger for each pair of an entity and what it does.
fn triggers(planned: &PlannedTrigger) -> Vec<Trigger> {
    watched(&planned.watched).unwrap_or_default()
}

/// The trigger for somebody who comes into `zone` or goes out of it.
fn in_zone(entity_id: &str, zone: &str, is_left: bool) -> Trigger {
    Trigger::Event {
        event_type: zone_event(is_left).to_owned(),
        event_data: Some(json!({ "entity_id": entity_id, "zone": zone })),
    }
}

fn hour(at: &At, weekday: &[Weekday]) -> Option<Trigger> {
    let At::Text(at) = at else { return None };
    let at = Some(at.clone()).filter(|at| !is_template(at))?;
    Some(if weekday.is_empty() {
        Trigger::Time { at }
    } else {
        let weekday = weekday.to_vec();
        Trigger::Weekly { at, weekday }
    })
}

fn watched(watched: &Watched) -> Option<Vec<Trigger>> {
    let lasts = |trigger: Trigger, lasting: &Option<Length>| match lasting {
        None => Some(trigger),
        Some(Length::Milliseconds(milliseconds)) => Some(Trigger::Lasting {
            trigger: Box::new(trigger),
            milliseconds: *milliseconds,
        }),
        Some(Length::Asked(_)) => None,
    };
    match watched {
        Watched::State {
            entity_ids,
            attribute: None,
            from,
            to,
            lasting,
        } => {
            let (from, to) = (sides(from)?, sides(to)?);
            let mut all = Vec::new();
            for entity_id in entity_ids {
                for from in &from {
                    for to in &to {
                        let trigger = Trigger::State {
                            entity_id: entity_id.clone(),
                            from: from.clone(),
                            to: to.clone(),
                        };
                        all.push(lasts(trigger, lasting)?);
                    }
                }
            }
            Some(all)
        }
        Watched::NumericState {
            entity_ids,
            attribute: None,
            above,
            below,
            value_template: None,
            lasting,
        } => {
            let (above, below) = numbers(above.as_ref(), below.as_ref())?;
            let of = |entity_id: &String| {
                let trigger = Trigger::NumericState {
                    entity_id: entity_id.clone(),
                    above,
                    below,
                };
                lasts(trigger, lasting)
            };
            entity_ids.iter().map(of).collect()
        }
        Watched::Template {
            value_template,
            lasting,
        } => {
            let value_template = value_template.clone();
            let trigger = Trigger::Template { value_template };
            lasts(trigger, lasting).map(|trigger| vec![trigger])
        }
        Watched::Time { at, weekday } => at.iter().map(|at| hour(at, weekday)).collect(),
        Watched::TimePattern {
            hours,
            minutes,
            seconds,
        } => Some(vec![Trigger::TimePattern {
            hours: hours.clone(),
            minutes: minutes.clone(),
            seconds: seconds.clone(),
        }]),
        Watched::Zone {
            entity_ids,
            zone,
            is_left,
        } => {
            let of = |entity_id: &String| in_zone(entity_id, zone, *is_left);
            Some(entity_ids.iter().map(of).collect())
        }
        Watched::Event {
            event_types,
            event_data,
            context: None,
        } => {
            if event_data.as_ref().is_some_and(has_template) {
                return None;
            }
            let of = |event_type: &String| {
                (!is_template(event_type)).then(|| Trigger::Event {
                    event_type: event_type.clone(),
                    event_data: event_data.clone(),
                })
            };
            event_types.iter().map(of).collect()
        }
        _ => None,
    }
}

fn has_template(value: &Json) -> bool {
    match value {
        Json::String(text) => is_template(text),
        Json::Array(items) => items.iter().any(has_template),
        Json::Object(fields) => fields
            .iter()
            .any(|(name, value)| is_template(name) || has_template(value)),
        _ => false,
    }
}

/// Whether [`actions`] leaves nothing out of `steps`.
fn are_whole(steps: &[Step], depth: usize) -> bool {
    let conditions = steps.iter().scan(depth, |depth, step| {
        let here = *depth;
        // What stands behind a condition is a block in it.
        *depth += usize::from(matches!(step.kind, StepKind::Check(_)));
        Some((step, here))
    });
    conditions
        .into_iter()
        .all(|(step, depth)| step.enabled.is_none() && !step.goes_on && is_whole(&step.kind, depth))
}

fn is_whole(kind: &StepKind, depth: usize) -> bool {
    let inside = |steps: &[Step]| are_whole(steps, depth + 1);
    let simple_all = |checks: &[Check]| checks.iter().all(|check| simple(check).is_some());
    match kind {
        StepKind::Check(check) => depth < DEEPEST && simple(check).is_some(),
        StepKind::Call {
            action,
            target: Json::Null,
            data,
            response_variable: None,
        } => !is_template(action) && !has_template(data) && action.contains('.'),
        StepKind::Scene(_) | StepKind::Delay(Length::Milliseconds(_)) => true,
        StepKind::WaitForTrigger {
            triggers,
            timeout,
            goes_on,
        } => {
            let is_simple = |trigger: &PlannedTrigger| {
                let has_more = trigger.id.is_some() || !trigger.variables.is_empty();
                let found = watched(&trigger.watched);
                !has_more && trigger.enabled.is_none() && found.is_some_and(|all| all.len() == 1)
            };
            let ends = match timeout {
                None => true,
                Some(Length::Milliseconds(_)) => !goes_on,
                Some(Length::Asked(_)) => false,
            };
            ends && triggers.len() == 1 && triggers.iter().all(is_simple)
        }
        StepKind::Repeat {
            rounds: Rounds::Count(count),
            steps,
        } => count.as_u64().is_some_and(|n| u32::try_from(n).is_ok()) && inside(steps),
        StepKind::Choose { options, default } => {
            let is_option =
                |option: &Choice| simple_all(&option.conditions) && inside(&option.steps);
            options.iter().all(is_option) && inside(default)
        }
        StepKind::If {
            conditions,
            then,
            otherwise,
        } => simple_all(conditions) && inside(then) && inside(otherwise),
        StepKind::Sequence(steps) => inside(steps),
        _ => false,
    }
}

/// The simple steps. The list has no step that ends the block it stands in,
/// which is what a condition between the steps does: the rest of the block
/// goes into an `if` instead, which comes to the same.
fn actions(steps: &[Step], depth: usize) -> Vec<Action> {
    let mut all = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        if let StepKind::Check(check) = &step.kind {
            if let Some(condition) = simple(check).filter(|_| depth < DEEPEST) {
                all.push(Action::If {
                    condition,
                    then: actions(&steps[index + 1..], depth + 1),
                    otherwise: Vec::new(),
                });
                break;
            }
            continue;
        }
        all.extend(action(&step.kind, depth));
    }
    all
}

fn action(kind: &StepKind, depth: usize) -> Vec<Action> {
    let inside = |steps: &[Step]| actions(steps, depth + 1);
    let one = match kind {
        StepKind::Call {
            action,
            target: Json::Null,
            data,
            ..
        } if !is_template(action) && !has_template(data) => {
            action
                .split_once('.')
                .map(|(domain, service)| Action::Service {
                    domain: domain.to_owned(),
                    service: service.to_owned(),
                    data: data.clone(),
                })
        }
        StepKind::Scene(id) => Some(Action::Scene {
            scene_id: id.clone(),
        }),
        StepKind::Delay(Length::Milliseconds(milliseconds)) => Some(Action::Delay {
            milliseconds: *milliseconds,
        }),
        StepKind::WaitForTrigger {
            triggers: waited,
            timeout,
            ..
        } => {
            let timeout_ms = match timeout {
                Some(Length::Milliseconds(milliseconds)) => Some(*milliseconds),
                _ => None,
            };
            let wait = |trigger| Action::WaitForTrigger {
                trigger,
                timeout_ms,
            };
            return waited.iter().flat_map(triggers).map(wait).collect();
        }
        StepKind::Repeat { rounds, steps } => {
            let count = match rounds {
                Rounds::Count(count) => count.as_u64().and_then(|n| u32::try_from(n).ok()),
                _ => None,
            };
            Some(Action::Repeat {
                count: count.unwrap_or(1),
                sequence: inside(steps),
            })
        }
        StepKind::Choose { options, default } => {
            let options = options.iter().map(|option| ChooseBranch {
                conditions: option.conditions.iter().filter_map(simple).collect(),
                sequence: inside(&option.steps),
            });
            Some(Action::Choose {
                choose: options.collect(),
                default: inside(default),
            })
        }
        StepKind::If {
            conditions,
            then,
            otherwise,
        } => {
            let conditions = conditions.iter().filter_map(simple).collect();
            Some(Action::If {
                condition: together(conditions, false),
                then: inside(then),
                otherwise: inside(otherwise),
            })
        }
        StepKind::Parallel(branches) => {
            return branches.iter().flat_map(|steps| inside(steps)).collect();
        }
        StepKind::Sequence(steps) => return inside(steps),
        _ => None,
    };
    one.into_iter().collect()
}
