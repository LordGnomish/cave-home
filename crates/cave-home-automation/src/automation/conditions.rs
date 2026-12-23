// SPDX-License-Identifier: Apache-2.0
//! Condition AST — port of `homeassistant/helpers/condition.py`.
//!
//! # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/condition.py`

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::{OffsetDateTime, Time};

use crate::automation::places;
use crate::automation::triggers::is_within;
use crate::clock::{Weekday, time_of_day};
use crate::error::{HassError, HassResult};
use crate::state::{State, StateMachine};
use crate::template::Template;

/// AST of a condition expression.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/condition.py`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "condition", rename_all = "snake_case")]
pub enum Condition {
    /// Entity is in one of the given states. For one that does not exist there
    /// is no answer, here and in the conditions below.
    ///
    /// # Upstream: `homeassistant/helpers/condition.py::async_state`
    State {
        entity_id: String,
        /// State value (or list of accepted values).
        state: ConditionStateValue,
    },

    /// Entity has been in one of the given states for longer than
    /// `milliseconds`: `for` of Home Assistant. What counts is the state it is
    /// in now, also if the one before is one of them as well.
    ///
    /// # Upstream: `homeassistant/helpers/condition.py::state` (`for_period`)
    Lasting {
        entity_id: String,
        state: ConditionStateValue,
        milliseconds: u64,
    },

    /// Entity numeric state is within bounds. An entity that is not there
    /// (`unavailable`, `unknown`) is not.
    ///
    /// # Upstream: `homeassistant/helpers/condition.py::async_numeric_state`
    NumericState {
        entity_id: String,
        #[serde(default)]
        above: Option<f64>,
        #[serde(default)]
        below: Option<f64>,
    },

    /// Template renders `true`, in upper or lower case. Nothing else meets
    /// the condition, not a number and not the word `on`.
    ///
    /// # Upstream: `homeassistant/helpers/condition.py::async_template`
    Template { value_template: String },

    /// It is `after` or later, and not yet `before`: two times of day,
    /// "HH:MM" or "HH:MM:SS", of which each can be left out.
    ///
    /// A day runs from midnight to midnight, so one bound alone leaves the
    /// rest of the day on its side, and no bound the whole day. A night has
    /// its end earlier on the clock than its beginning: `after: "23:15"` with
    /// `before: "05:40"` goes on into the next morning. So does everything
    /// between two equal bounds, which is the whole day.
    ///
    /// Both can be events of the sun instead, as in a trigger
    /// ([`Trigger::Time`](crate::automation::Trigger::Time)): what holds then
    /// is told in `places.rs`.
    ///
    /// The time is what the clock of the home shows
    /// ([`StateMachine::clock`]). On a day on which it is turned back an hour
    /// comes twice, and it belongs to the window both times.
    ///
    /// # Upstream: `homeassistant/helpers/condition.py::time`
    Time {
        #[serde(default)]
        after: Option<String>,
        #[serde(default)]
        before: Option<String>,
    },

    /// It is one of these days, in the time zone of the home. The hours of a
    /// night belong to the day they are in: at one o'clock in the night to
    /// Sunday it is Sunday.
    ///
    /// # Upstream: `homeassistant/helpers/condition.py::time`
    Weekday { weekday: Vec<Weekday> },

    /// All children must evaluate true. One without an answer counts only if
    /// no other one is false.
    ///
    /// # Upstream: `homeassistant/helpers/condition.py::async_and_from_config`
    And { conditions: Vec<Self> },

    /// Any child evaluating true is enough, also next to one without an answer.
    ///
    /// # Upstream: `homeassistant/helpers/condition.py::async_or_from_config`
    Or { conditions: Vec<Self> },

    /// None of the children may evaluate true. One without an answer counts
    /// only if no other one is.
    ///
    /// # Upstream: `homeassistant/helpers/condition.py::async_not_from_config`
    Not { conditions: Vec<Self> },
}

/// "state" condition accepts either a single value or a list.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConditionStateValue {
    Single(String),
    Many(Vec<String>),
    /// Inside one of these zones, whatever the state is: `condition: zone` of
    /// Home Assistant. Nobody knows since when, so it cannot be asked for how
    /// long.
    ///
    /// # Upstream: `homeassistant/components/zone/condition.py`
    Inside {
        inside: Vec<String>,
    },
}

impl ConditionStateValue {
    fn matches(&self, value: &str) -> bool {
        match self {
            Self::Single(s) => s == value,
            Self::Many(v) => v.iter().any(|s| s == value),
            Self::Inside { .. } => false,
        }
    }
}

impl Condition {
    /// Evaluate this condition.
    pub fn evaluate(&self, sm: &Arc<StateMachine>) -> HassResult<bool> {
        self.evaluate_at(sm, sm.clock().now())
    }

    /// The same at the time `now`. All parts of a condition get the same one:
    /// otherwise the hour could be looked at in front of midnight, and the day
    /// of the week behind it.
    fn evaluate_at(&self, sm: &Arc<StateMachine>, now: OffsetDateTime) -> HassResult<bool> {
        match self {
            Self::State {
                entity_id,
                state: ConditionStateValue::Inside { inside },
            } => places::is_inside(entity_id, inside, sm),
            Self::State { entity_id, state } => Ok(state.matches(&known(sm, entity_id)?.state)),
            Self::Lasting {
                entity_id,
                state,
                milliseconds,
            } => {
                let s = known(sm, entity_id)?;
                let lasted = now - s.last_changed;
                Ok(state.matches(&s.state) && lasted > Duration::from_millis(*milliseconds))
            }
            Self::NumericState {
                entity_id,
                above,
                below,
            } => is_within(entity_id, &known(sm, entity_id)?.state, *above, *below),
            Self::Template { value_template } => {
                let rendered = Template::new(value_template, sm.clone()).render(&Value::Null)?;
                Ok(rendered.trim().eq_ignore_ascii_case("true"))
            }
            Self::Time { after, before } => {
                let (after, before) = (after.as_deref(), before.as_deref());
                places::is_met_by_the_sun(sm.clock(), now, after, before)?.map_or_else(
                    || time_window_contains(seconds_of_day(now), after, before),
                    Ok,
                )
            }
            Self::Weekday { weekday } => Ok(weekday.contains(&now.weekday().into())),
            Self::And { conditions } => Ok(!any_is(conditions, false, sm, now)?),
            Self::Or { conditions } => any_is(conditions, true, sm, now),
            Self::Not { conditions } => Ok(!any_is(conditions, true, sm, now)?),
        }
    }
}

/// Whether the answer of one of `conditions` is `wanted`. One that has no
/// answer hides nothing: the others are asked as well, and the first error is
/// that of the whole only if none of them says it.
///
/// # Upstream: `homeassistant/helpers/condition.py::{And,Or,Not}ConditionChecker`
fn any_is(
    conditions: &[Condition],
    wanted: bool,
    sm: &Arc<StateMachine>,
    now: OffsetDateTime,
) -> HassResult<bool> {
    let mut first = None;
    for condition in conditions {
        match condition.evaluate_at(sm, now) {
            Ok(answer) if answer == wanted => return Ok(true),
            Ok(_) => {}
            Err(error) => first = first.or(Some(error)),
        }
    }
    first.map_or(Ok(false), Err)
}

/// The state of `entity_id`. Without one there is nothing to say, not even
/// that it is not in a certain state: a mistyped id must not meet a `not`.
///
/// # Upstream: `homeassistant/helpers/condition.py::state`
fn known(sm: &StateMachine, entity_id: &str) -> HassResult<State> {
    sm.get(entity_id)
        .ok_or_else(|| HassError::ConditionError(format!("unknown entity {entity_id}")))
}

/// Whether every one of `conditions` is met. One that cannot be answered (a
/// template with an error, a state that is not a number) is not met: that is
/// logged, and what asked goes on as if the answer were no.
///
/// # Upstream: `homeassistant/helpers/script.py::_test_conditions`
pub(crate) fn all_met(conditions: &[Condition], sm: &Arc<StateMachine>) -> bool {
    let now = sm.clock().now();
    conditions.iter().all(|condition| {
        condition.evaluate_at(sm, now).unwrap_or_else(|err| {
            tracing::warn!(
                target: "cave_home_automation::conditions",
                error = %err,
                "a condition has no answer and counts as not met"
            );
            false
        })
    })
}

/// The seconds of a day, on every day a clock shows.
const DAY: u32 = 86_400;

/// Seconds since midnight on `t`'s own clock (its offset is kept as is).
fn seconds_of_day(t: OffsetDateTime) -> u32 {
    seconds(t.time())
}

fn seconds(time: Time) -> u32 {
    u32::from(time.hour()) * 3600 + u32::from(time.minute()) * 60 + u32::from(time.second())
}

/// Whether the `time` condition holds at `now_sec`, in seconds since
/// midnight. The second of `after` belongs to it, that of `before` does not.
///
/// With `after` later than `before`, or equal to it, it holds in two pieces of
/// the day, the one behind `after` and the one in front of `before`: together
/// they are a night. Otherwise it holds in the one piece between them. A bound
/// that is not there is the midnight on its side.
///
/// Both bounds are read before anything is compared — whether the window
/// crosses midnight depends on both — so a bad bound is an error at any
/// time of day, `after` first.
fn time_window_contains(
    now_sec: u32,
    after: Option<&str>,
    before: Option<&str>,
) -> HassResult<bool> {
    let after = time_bound("after", after)?.unwrap_or(0);
    let before = time_bound("before", before)?.unwrap_or(DAY);
    Ok(if after < before {
        (after..before).contains(&now_sec)
    } else {
        now_sec >= after || now_sec < before
    })
}

/// Seconds since midnight of the `after` / `before` bound called `name`,
/// if it is set; a `"bad <name>: <value>"` error if it is not a time.
fn time_bound(name: &str, value: Option<&str>) -> HassResult<Option<u32>> {
    value
        .map(|v| {
            let time = time_of_day(v).map(seconds);
            time.ok_or_else(|| HassError::ConditionError(format!("bad {name}: {v}")))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_bus::InMemoryEventBus;
    use std::collections::BTreeMap;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn machine_with(entity_id: &str, state: &str) -> HassResult<Arc<StateMachine>> {
        let sm = Arc::new(StateMachine::new(Arc::new(InMemoryEventBus::new())));
        sm.async_set(entity_id, state, BTreeMap::new(), false, None)?;
        Ok(sm)
    }

    /// Upstream-test: `tests/helpers/test_condition.py::test_state_raises`
    #[test]
    fn state_condition_matches() -> TestResult {
        let sm = machine_with("light.kitchen", "on")?;
        let c = Condition::State {
            entity_id: "light.kitchen".into(),
            state: ConditionStateValue::Single("on".into()),
        };
        assert!(c.evaluate(&sm)?);

        let c_off = Condition::State {
            entity_id: "light.kitchen".into(),
            state: ConditionStateValue::Single("off".into()),
        };
        assert!(!c_off.evaluate(&sm)?);

        let c_many = Condition::State {
            entity_id: "light.kitchen".into(),
            state: ConditionStateValue::Many(vec!["off".into(), "on".into()]),
        };
        assert!(c_many.evaluate(&sm)?);
        Ok(())
    }

    /// Upstream-test: `tests/helpers/test_condition.py::test_and_condition`
    #[test]
    fn and_condition_short_circuits() -> TestResult {
        let sm = machine_with("light.kitchen", "on")?;
        let c = Condition::And {
            conditions: vec![
                Condition::State {
                    entity_id: "light.kitchen".into(),
                    state: ConditionStateValue::Single("on".into()),
                },
                Condition::State {
                    entity_id: "light.kitchen".into(),
                    state: ConditionStateValue::Single("on".into()),
                },
            ],
        };
        assert!(c.evaluate(&sm)?);

        let c_no = Condition::And {
            conditions: vec![
                Condition::State {
                    entity_id: "light.kitchen".into(),
                    state: ConditionStateValue::Single("on".into()),
                },
                Condition::State {
                    entity_id: "light.kitchen".into(),
                    state: ConditionStateValue::Single("off".into()),
                },
            ],
        };
        assert!(!c_no.evaluate(&sm)?);
        Ok(())
    }

    /// Upstream-test: `tests/helpers/test_condition.py::test_or_condition`
    #[test]
    fn or_condition_short_circuits() -> TestResult {
        let sm = machine_with("light.kitchen", "off")?;
        let c = Condition::Or {
            conditions: vec![
                Condition::State {
                    entity_id: "light.kitchen".into(),
                    state: ConditionStateValue::Single("on".into()),
                },
                Condition::State {
                    entity_id: "light.kitchen".into(),
                    state: ConditionStateValue::Single("off".into()),
                },
            ],
        };
        assert!(c.evaluate(&sm)?);
        Ok(())
    }

    /// Upstream-test: `tests/helpers/test_condition.py::test_not_condition`
    #[test]
    fn not_condition_negates() -> TestResult {
        let sm = machine_with("light.kitchen", "on")?;
        let c = Condition::Not {
            conditions: vec![Condition::State {
                entity_id: "light.kitchen".into(),
                state: ConditionStateValue::Single("off".into()),
            }],
        };
        assert!(c.evaluate(&sm)?);
        Ok(())
    }

    #[test]
    fn numeric_state_condition_evaluates() -> TestResult {
        let sm = machine_with("sensor.temp", "22")?;
        let c = Condition::NumericState {
            entity_id: "sensor.temp".into(),
            above: Some(20.0),
            below: Some(30.0),
        };
        assert!(c.evaluate(&sm)?);
        Ok(())
    }

    #[test]
    fn numeric_state_condition_bounds_are_strict() -> TestResult {
        let sm = machine_with("sensor.temp", "20")?;
        let above = Condition::NumericState {
            entity_id: "sensor.temp".into(),
            above: Some(20.0),
            below: None,
        };
        assert!(!above.evaluate(&sm)?);
        let below = Condition::NumericState {
            entity_id: "sensor.temp".into(),
            above: None,
            below: Some(20.0),
        };
        assert!(!below.evaluate(&sm)?);
        let window = Condition::NumericState {
            entity_id: "sensor.temp".into(),
            above: Some(19.5),
            below: Some(20.5),
        };
        assert!(window.evaluate(&sm)?);
        Ok(())
    }

    #[test]
    fn numeric_state_condition_never_matches_nan() -> TestResult {
        // "NaN" parses as a number but is neither above nor below anything.
        let sm = machine_with("sensor.temp", "NaN")?;
        let above = Condition::NumericState {
            entity_id: "sensor.temp".into(),
            above: Some(20.0),
            below: None,
        };
        assert!(!above.evaluate(&sm)?);
        let below = Condition::NumericState {
            entity_id: "sensor.temp".into(),
            above: None,
            below: Some(20.0),
        };
        assert!(!below.evaluate(&sm)?);
        Ok(())
    }

    fn empty_machine() -> Arc<StateMachine> {
        Arc::new(StateMachine::new(Arc::new(InMemoryEventBus::new())))
    }

    fn time_condition(after: Option<&str>, before: Option<&str>) -> Condition {
        Condition::Time {
            after: after.map(str::to_owned),
            before: before.map(str::to_owned),
        }
    }

    /// The message of a `ConditionError`, if `result` is one.
    fn condition_error(result: HassResult<bool>) -> Option<String> {
        match result {
            Err(HassError::ConditionError(msg)) => Some(msg),
            _ => None,
        }
    }

    /// Check the window at each `(hour, minute, second, expected)` row.
    #[track_caller]
    fn assert_window(
        after: Option<&str>,
        before: Option<&str>,
        rows: &[(u32, u32, u32, bool)],
    ) -> TestResult {
        for &(h, m, s, expected) in rows {
            let got = time_window_contains(h * 3600 + m * 60 + s, after, before)?;
            assert_eq!(
                got, expected,
                "after={after:?} before={before:?} at {h:02}:{m:02}:{s:02}"
            );
        }
        Ok(())
    }

    #[test]
    fn seconds_of_day_counts_from_midnight_on_the_given_clock() {
        use time::macros::datetime;

        assert_eq!(seconds_of_day(datetime!(2026-11-23 00:00:00 UTC)), 0);
        assert_eq!(seconds_of_day(datetime!(2026-11-23 06:00:00 UTC)), 21_600);
        assert_eq!(seconds_of_day(datetime!(2026-11-23 23:59:59 UTC)), 86_399);
        // Sub-second precision is dropped, not rounded.
        assert_eq!(
            seconds_of_day(datetime!(2026-11-23 21:59:59.999 UTC)),
            79_199
        );
        // The value's own offset is used; nothing is converted to UTC.
        assert_eq!(seconds_of_day(datetime!(2026-11-23 22:30:15 +1)), 81_015);
    }

    #[test]
    fn time_window_same_day_includes_after_and_excludes_before() -> TestResult {
        assert_window(
            Some("08:00"),
            Some("17:00"),
            &[
                (0, 0, 0, false),
                (7, 59, 59, false),
                (8, 0, 0, true),
                (12, 0, 0, true),
                (16, 59, 59, true),
                (17, 0, 0, false),
                (23, 59, 59, false),
            ],
        )
    }

    #[test]
    fn time_window_crossing_midnight_wraps_to_the_next_day() -> TestResult {
        assert_window(
            Some("22:00"),
            Some("06:00"),
            &[
                (21, 59, 59, false),
                (22, 0, 0, true),
                (23, 59, 59, true),
                (0, 0, 0, true),
                (5, 59, 59, true),
                (6, 0, 0, false),
                (12, 0, 0, false),
            ],
        )
    }

    #[test]
    fn time_window_with_only_after_runs_until_midnight() -> TestResult {
        assert_window(
            Some("22:00"),
            None,
            &[
                (0, 0, 0, false),
                (21, 59, 59, false),
                (22, 0, 0, true),
                (23, 59, 59, true),
            ],
        )
    }

    #[test]
    fn time_window_with_only_before_runs_from_midnight() -> TestResult {
        assert_window(
            None,
            Some("06:00"),
            &[
                (0, 0, 0, true),
                (5, 59, 59, true),
                (6, 0, 0, false),
                (23, 59, 59, false),
            ],
        )
    }

    #[test]
    fn time_window_without_bounds_always_matches() -> TestResult {
        assert_window(
            None,
            None,
            &[(0, 0, 0, true), (12, 0, 0, true), (23, 59, 59, true)],
        )
    }

    /// `after` is not earlier than `before`, so only what lies in front of the
    /// one and behind the other is left out, and that is nothing.
    #[test]
    fn time_window_with_equal_bounds_is_the_whole_day() -> TestResult {
        let always = [
            (0, 0, 0, true),
            (11, 59, 59, true),
            (12, 0, 0, true),
            (12, 0, 1, true),
            (23, 59, 59, true),
        ];
        assert_window(Some("12:00"), Some("12:00"), &always)?;
        // The same instant written with and without seconds.
        assert_window(Some("12:00"), Some("12:00:00"), &always)?;
        assert_window(Some("00:00"), Some("00:00"), &always)
    }

    #[test]
    fn time_window_same_day_accepts_times_with_and_without_seconds() -> TestResult {
        assert_window(
            Some("08:00"),
            Some("08:00:01"),
            &[(7, 59, 59, false), (8, 0, 0, true), (8, 0, 1, false)],
        )?;
        assert_window(
            Some("08:00:30"),
            Some("17:30"),
            &[
                (8, 0, 29, false),
                (8, 0, 30, true),
                (17, 29, 59, true),
                (17, 30, 0, false),
            ],
        )
    }

    #[test]
    fn time_window_crossing_midnight_accepts_times_with_and_without_seconds() -> TestResult {
        assert_window(
            Some("22:00:30"),
            Some("06:00"),
            &[
                (22, 0, 29, false),
                (22, 0, 30, true),
                (5, 59, 59, true),
                (6, 0, 0, false),
            ],
        )?;
        assert_window(
            Some("22:00"),
            Some("06:00:15"),
            &[
                (21, 59, 59, false),
                (22, 0, 0, true),
                (6, 0, 14, true),
                (6, 0, 15, false),
            ],
        )
    }

    #[test]
    fn time_window_rejects_a_bad_after() {
        for bad in ["nope", "", "22", "aa:bb", "22:xx", "-1:00"] {
            for now_sec in [0, 43_200, 86_399] {
                assert_eq!(
                    condition_error(time_window_contains(now_sec, Some(bad), None)),
                    Some(format!("bad after: {bad}")),
                    "after={bad:?} at second {now_sec}"
                );
            }
        }
        // `after` is checked first, so it wins when both bounds are bad.
        assert_eq!(
            condition_error(time_window_contains(0, Some("nope"), Some("nah"))),
            Some("bad after: nope".to_owned())
        );
    }

    #[test]
    fn time_window_rejects_a_bad_before() {
        for bad in ["nope", "", "06", "aa:bb", "06:xx", "-1:00"] {
            for now_sec in [0, 43_200, 86_399] {
                assert_eq!(
                    condition_error(time_window_contains(now_sec, None, Some(bad))),
                    Some(format!("bad before: {bad}")),
                    "before={bad:?} at second {now_sec}"
                );
            }
        }
    }

    /// Whether the window crosses midnight is only known once both bounds
    /// are read, so a bad `before` is an error at any time of day — also
    /// while `now` is still ahead of `after`.
    #[test]
    fn time_window_rejects_a_bad_before_at_any_time_of_day() {
        for now_sec in [0, 36_000, 79_199, 79_200, 86_399] {
            assert_eq!(
                condition_error(time_window_contains(now_sec, Some("22:00"), Some("nope"))),
                Some("bad before: nope".to_owned()),
                "at second {now_sec}"
            );
        }
    }

    /// Both windows cross midnight and together they cover the whole day
    /// (18:00–12:00 and 10:00–02:00), so one of them holds whenever this
    /// runs.
    #[test]
    fn time_condition_crossing_midnight_matches_through_evaluate() -> TestResult {
        let sm = empty_machine();
        let c = Condition::Or {
            conditions: vec![
                time_condition(Some("18:00"), Some("12:00")),
                time_condition(Some("10:00"), Some("02:00")),
            ],
        };
        assert!(c.evaluate(&sm)?);
        Ok(())
    }

    /// Results that do not depend on when the test runs.
    #[test]
    fn time_condition_fixed_results_through_evaluate() -> TestResult {
        let sm = empty_machine();
        assert!(time_condition(None, None).evaluate(&sm)?);
        assert!(time_condition(Some("00:00"), None).evaluate(&sm)?);
        // Two bounds that are the same time leave nothing out.
        assert!(time_condition(None, Some("00:00")).evaluate(&sm)?);
        assert!(time_condition(Some("12:00"), Some("12:00")).evaluate(&sm)?);
        // Two same-day windows that never overlap.
        let disjoint = Condition::And {
            conditions: vec![
                time_condition(Some("02:00"), Some("10:00")),
                time_condition(Some("12:00"), Some("18:00")),
            ],
        };
        assert!(!disjoint.evaluate(&sm)?);
        Ok(())
    }

    #[test]
    fn time_condition_reports_bad_bounds_through_evaluate() {
        let sm = empty_machine();
        assert_eq!(
            condition_error(time_condition(Some("nope"), None).evaluate(&sm)),
            Some("bad after: nope".to_owned())
        );
        assert_eq!(
            condition_error(time_condition(None, Some("nope")).evaluate(&sm)),
            Some("bad before: nope".to_owned())
        );
        assert_eq!(
            condition_error(time_condition(Some("00:00"), Some("nope")).evaluate(&sm)),
            Some("bad before: nope".to_owned())
        );
        assert_eq!(
            condition_error(time_condition(Some("nope"), Some("nah")).evaluate(&sm)),
            Some("bad after: nope".to_owned())
        );
    }

    #[test]
    fn time_condition_serialized_form_is_stable() -> TestResult {
        let night = time_condition(Some("22:00"), Some("06:00"));
        assert_eq!(
            serde_json::to_value(&night)?,
            serde_json::json!({"condition": "time", "after": "22:00", "before": "06:00"})
        );
        assert_eq!(
            serde_json::to_value(time_condition(None, None))?,
            serde_json::json!({"condition": "time", "after": null, "before": null})
        );
        let parsed: Condition =
            serde_json::from_value(serde_json::json!({"condition": "time", "after": "22:00"}))?;
        assert!(matches!(
            &parsed,
            Condition::Time { after: Some(a), before: None } if a == "22:00"
        ));
        Ok(())
    }
}
