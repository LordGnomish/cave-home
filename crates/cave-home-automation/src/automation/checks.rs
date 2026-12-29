// SPDX-License-Identifier: Apache-2.0
//! Whether the conditions of a [`Plan`](super::plan::Plan) are met, and what
//! triggers and conditions have in common: how long something takes, what a
//! number is measured by, which entities are meant.

use std::sync::Arc;
use std::time::Duration;

use minijinja::value::Value;
use serde_json::Value as Json;
use time::OffsetDateTime;

use super::conditions::{any_is, known, minute_window};
use super::plan::{Aim, Check, Kind, Length, Limit};
use crate::clock::time_of_day;
use crate::error::{HassError, HassResult};
use crate::num::{is_above, is_below};
use crate::rules::LONGEST_WAIT;
use crate::state::{STATE_UNAVAILABLE, STATE_UNKNOWN, State, StateMachine, valid_entity_id};
use crate::template::{self, Template, Variables, states, value};

/// A home at one moment, with the variables of whoever asks.
#[derive(Clone, Copy)]
pub struct Moment<'m> {
    pub home: &'m Arc<StateMachine>,
    pub now: OffsetDateTime,
    pub variables: &'m Variables,
}

impl<'m> Moment<'m> {
    pub fn new(home: &'m Arc<StateMachine>, variables: &'m Variables) -> Self {
        Self {
            home,
            now: home.clock().now(),
            variables,
        }
    }

    /// Whether all of `checks` are met, `None` if one that has no answer
    /// comes before the first that is not. That is logged.
    ///
    /// # Upstream: `homeassistant/helpers/script.py::_test_conditions`
    pub fn meets(&self, checks: &[Check]) -> Option<bool> {
        for check in checks {
            match self.answer(check) {
                Ok(Some(false)) => return Some(false),
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(
                        target: "cave_home_automation::conditions",
                        %error,
                        "a condition has no answer and counts as not met — look at how it is \
                         written"
                    );
                    return None;
                }
            }
        }
        Some(true)
    }

    /// The answer of `check`, `None` if it is turned off.
    fn answer(&self, check: &Check) -> HassResult<Option<bool>> {
        let answer = match check {
            Check::Enabled { enabled, check } => {
                return if is_enabled(enabled, self.home, &Variables::new())? {
                    self.answer(check)
                } else {
                    Ok(None)
                };
            }
            Check::Simple(condition) => condition.evaluate_at(self)?,
            Check::State {
                entity_ids,
                attribute,
                states,
                lasting,
                any,
            } => {
                let is =
                    |id: &String| self.is_in(id, attribute.as_deref(), states, lasting.as_ref());
                Self::of_entities(entity_ids, *any, is)?
            }
            Check::NumericState {
                entity_ids,
                attribute,
                above,
                below,
                value_template,
            } => {
                let measure = Measure {
                    attribute: attribute.as_deref(),
                    above: above.as_ref(),
                    below: below.as_ref(),
                    value_template: value_template.as_deref(),
                };
                let is = |id: &String| {
                    let state = known(self.home, id)?;
                    measure.holds(&state, self.home, self.variables)
                };
                Self::of_entities(entity_ids, false, is)?
            }
            Check::Time { after, before } => {
                let after = after.as_ref().map(|text| self.time_of(text)).transpose()?;
                let before = before.as_ref().map(|text| self.time_of(text)).transpose()?;
                minute_window(self.now, after, before)
            }
            Check::Trigger(ids) => {
                let trigger = self.variables.get("trigger");
                let id = trigger.and_then(|trigger| trigger.get_attr("id").ok());
                let id = id.filter(|id| !id.is_undefined() && !id.is_none());
                id.is_some_and(|id| ids.contains(&id.to_string()))
            }
            Check::Entities {
                aim,
                states,
                any,
                lasting,
            } => self.entities_are(aim, states, *any, lasting.as_ref())?,
            Check::And(checks) => !self.any(checks, false)?,
            Check::Or(checks) => self.any(checks, true)?,
            Check::Not(checks) => !self.any(checks, true)?,
        };
        Ok(Some(answer))
    }

    /// Whether the answer of one of `checks` is `wanted`.
    fn any(&self, checks: &[Check], wanted: bool) -> HassResult<bool> {
        any_is(
            checks
                .iter()
                .filter_map(|check| self.answer(check).transpose()),
            wanted,
        )
    }

    /// Of several entities one has to be so, or all of them.
    fn of_entities(
        ids: &[String],
        any: bool,
        is: impl Fn(&String) -> HassResult<bool>,
    ) -> HassResult<bool> {
        if any {
            any_is(ids.iter().map(is), true)
        } else {
            any_is(ids.iter().map(is), false).map(|one_is_not| !one_is_not)
        }
    }

    fn is_in(
        &self,
        id: &str,
        attribute: Option<&str>,
        wanted: &[Json],
        lasting: Option<&Length>,
    ) -> HassResult<bool> {
        let state = known(self.home, id)?;
        let Some(value) = value_of(&state, attribute) else {
            return Ok(false);
        };
        let mut is_one = false;
        for wanted in wanted {
            let helper = wanted.as_str().filter(|id| is_helper(id));
            is_one = match helper {
                Some(helper) => is_same(&value, &Json::String(known(self.home, helper)?.state)),
                None => is_same(&value, wanted),
            };
            if is_one {
                break;
            }
        }
        let Some(lasting) = lasting.filter(|_| is_one) else {
            return Ok(is_one);
        };
        let length = duration(lasting, self.home, self.variables)?;
        Ok(self.now - state.last_changed > length)
    }

    /// The time of day that `text` is, or that the entity says that it names.
    ///
    /// # Upstream: `homeassistant/helpers/condition/conditions.py::time`
    fn time_of(&self, text: &str) -> HassResult<time::Time> {
        if let Some(time) = time_of_day(text) {
            return Ok(time);
        }
        let state = known(self.home, text)?;
        let moment = said_by(&state, self.home);
        let time = moment.map(|said| match said {
            Said::Daily(time) => time,
            Said::Once(moment) | Said::At(moment) => self.home.clock().show(moment).time(),
        });
        time.ok_or_else(|| HassError::ConditionError(format!("`{text}` says no time")))
    }

    /// # Upstream: `homeassistant/helpers/condition/entity_condition.py::EntityConditionBase`
    fn entities_are(
        &self,
        aim: &Aim,
        states: &[Json],
        any: bool,
        lasting: Option<&Length>,
    ) -> HassResult<bool> {
        let length = lasting.map(|length| duration(length, self.home, self.variables));
        let length = length.transpose()?.unwrap_or_default();
        let is = |(state, kind): &(State, Kind)| {
            let is_in = has_one_of(state, kind, states);
            let since = if kind.attribute.is_some() {
                state.last_updated
            } else {
                state.last_changed
            };
            is_in && (length.is_zero() || self.now - since >= length)
        };
        let targeted = targeted(aim, self.home);
        let mut there = targeted.iter().filter(|(state, _)| is_there(state));
        Ok(if any { there.any(is) } else { there.all(is) })
    }
}

/// Whether `state` says something: neither `unavailable` nor `unknown`.
pub fn is_there(state: &State) -> bool {
    !matches!(state.state.as_str(), STATE_UNAVAILABLE | STATE_UNKNOWN)
}

/// Whether what counts about `state` is one of `wanted`.
pub fn has_one_of(state: &State, kind: &Kind, wanted: &[Json]) -> bool {
    let value = value_of(state, kind.attribute.as_deref()).unwrap_or_default();
    wanted.iter().any(|wanted| is_same(&value, wanted))
}

/// Whether `aim` is about `entity_id`, which is of one of its kinds.
pub fn is_targeted(aim: &Aim, entity_id: &str, home: &StateMachine) -> bool {
    let has = |all: &[String], id: Option<&String>| id.is_some_and(|id| all.contains(id));
    if aim.entity_ids.iter().any(|id| id == entity_id) {
        return true;
    }
    let Some(places) = home.places() else {
        return false;
    };
    let Some(entity) = places.entity(entity_id) else {
        return false;
    };
    if has(&aim.device_ids, entity.device_id.as_ref()) || entity.area_id.is_some() {
        return has(&aim.device_ids, entity.device_id.as_ref())
            || has(&aim.area_ids, entity.area_id.as_ref());
    }
    let device = entity.device_id.and_then(|id| places.device(&id));
    device.is_some_and(|device| has(&aim.area_ids, device.area_id.as_ref()))
}

/// The entities `aim` is about that have a state, each with what it is.
pub fn targeted(aim: &Aim, home: &StateMachine) -> Vec<(State, Kind)> {
    let mut ids = aim.entity_ids.clone();
    if let Some(places) = home
        .places()
        .filter(|_| !aim.device_ids.is_empty() || !aim.area_ids.is_empty())
    {
        let devices = places.devices();
        let is_in = |area: &Option<String>| {
            area.as_ref()
                .is_some_and(|area| aim.area_ids.contains(area))
        };
        for entity in places.entities() {
            let device = devices
                .iter()
                .find(|d| entity.device_id.as_ref() == Some(&d.id));
            let of_device = device.is_some_and(|device| {
                aim.device_ids.contains(&device.id)
                    || (entity.area_id.is_none() && is_in(&device.area_id))
            });
            if (of_device || is_in(&entity.area_id)) && !ids.contains(&entity.entity_id) {
                ids.push(entity.entity_id);
            }
        }
    }
    let states = ids.iter().filter_map(|id| home.get(id));
    states
        .filter_map(|state| {
            let kind = kind_of(&state, &aim.kinds)?.clone();
            Some((state, kind))
        })
        .collect()
}

/// The one of `kinds` that `state` is of.
pub fn kind_of<'k>(state: &State, kinds: &'k [Kind]) -> Option<&'k Kind> {
    let class = state.attributes.get("device_class").and_then(Json::as_str);
    kinds.iter().find(|kind| {
        kind.domain == state.domain
            && kind
                .device_class
                .as_ref()
                .is_none_or(|wanted| class == Some(wanted))
    })
}

/// The state, or the attribute `name`, if there is one.
pub fn value_of(state: &State, name: Option<&str>) -> Option<Json> {
    name.map_or_else(
        || Some(Json::String(state.state.clone())),
        |name| state.attributes.get(name).cloned(),
    )
}

/// Whether two values are the same for Python: `1` is `1.0` and `true`.
pub fn is_same(a: &Json, b: &Json) -> bool {
    let number = |value: &Json| match value {
        Json::Bool(yes) => Some(f64::from(u8::from(*yes))),
        Json::Number(number) => number.as_f64(),
        _ => None,
    };
    match (number(a), number(b)) {
        (Some(a), Some(b)) => (a - b).abs() <= 0.0,
        (None, None) => a == b,
        _ => false,
    }
}

/// Whether `text` is the id of a helper, which stands for its state in a
/// condition (`INPUT_ENTITY_ID`).
pub fn is_helper(text: &str) -> bool {
    const HELPERS: [&str; 5] = [
        "input_select.",
        "input_text.",
        "input_number.",
        "input_boolean.",
        "input_datetime.",
    ];
    HELPERS.iter().any(|helper| text.starts_with(helper)) && valid_entity_id(text)
}

/// What the number of an entity is measured by.
///
/// # Upstream: `homeassistant/helpers/condition/conditions.py::async_numeric_state`
#[derive(Clone, Copy)]
pub struct Measure<'m> {
    pub attribute: Option<&'m str>,
    pub above: Option<&'m Limit>,
    pub below: Option<&'m Limit>,
    pub value_template: Option<&'m str>,
}

impl Measure<'_> {
    /// Whether the number of `state` lies between the limits. One that is not
    /// there does not.
    pub fn holds(
        &self,
        state: &State,
        home: &Arc<StateMachine>,
        variables: &Variables,
    ) -> HassResult<bool> {
        let id = &state.entity_id;
        let Some(of_state) = value_of(state, self.attribute) else {
            return Ok(false);
        };
        let value = match self.value_template {
            None => of_state,
            Some(template) => {
                let mut variables = variables.clone();
                let shown = states::shown(state.clone(), home.clock());
                variables.insert("state".to_owned(), shown);
                let value = Template::new(template, home.clone()).value(&variables);
                value.map_err(|error| HassError::ConditionError(error.to_string()))?
            }
        };
        if value.is_null() || is_nothing(value.as_str()) {
            return Ok(false);
        }
        let number = number_in(&value).ok_or_else(|| {
            // The state itself is left out: this ends in the log.
            HassError::ConditionError(format!("the state of {id} is not numeric"))
        })?;
        let is_beyond = |limit: Option<&Limit>, is: fn(f64, f64) -> bool| -> HassResult<bool> {
            let limit = match limit {
                None => return Ok(true),
                Some(Limit::Number(limit)) => *limit,
                Some(Limit::Entity(id)) => {
                    let limit = known(home, id)?.state;
                    if is_nothing(Some(&limit)) {
                        return Ok(false);
                    }
                    number_in(&Json::String(limit)).ok_or_else(|| {
                        HassError::ConditionError(format!("the state of {id} is not numeric"))
                    })?
                }
            };
            Ok(is(number, limit))
        };
        Ok((self.above.is_some() || self.below.is_some())
            && is_beyond(self.below, is_below)?
            && is_beyond(self.above, is_above)?)
    }
}

fn is_nothing(state: Option<&str>) -> bool {
    matches!(state, Some(STATE_UNAVAILABLE | STATE_UNKNOWN))
}

fn number_in(value: &Json) -> Option<f64> {
    match value {
        Json::String(text) => text.trim().parse().ok(),
        Json::Bool(yes) => Some(f64::from(u8::from(*yes))),
        other => other.as_f64(),
    }
}

/// How long `length` is.
///
/// # Errors
/// A template in it has no answer, it is no time, or longer than a rule can
/// wait.
pub fn duration(
    length: &Length,
    home: &Arc<StateMachine>,
    variables: &Variables,
) -> HassResult<Duration> {
    match length {
        Length::Milliseconds(milliseconds) => Ok(Duration::from_millis(*milliseconds)),
        Length::Asked(asked) => {
            let given = template::filled_in(asked, home, variables)?;
            seconds_in(&given)
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                .filter(|length| *length <= Duration::from_millis(LONGEST_WAIT))
                .ok_or_else(|| {
                    let kind = value::kind(&given);
                    HassError::TemplateError(format!(
                        "this {kind} is not a time that a rule can wait"
                    ))
                })
        }
    }
}

/// The seconds of a duration in one of its forms: a number, `00:05:00`, or a
/// block with `minutes` and the like (`cv.time_period`).
fn seconds_in(value: &Json) -> Option<f64> {
    match value {
        Json::Object(parts) if !parts.is_empty() => {
            let mut seconds = 0.0;
            for (name, count) in parts {
                let length = match name.as_str() {
                    "days" => 86_400.0,
                    "hours" => 3_600.0,
                    "minutes" => 60.0,
                    "seconds" => 1.0,
                    "milliseconds" => 0.001,
                    _ => return None,
                };
                seconds = number_in(count)?.mul_add(length, seconds);
            }
            Some(seconds)
        }
        Json::String(text) if text.contains(':') => {
            let whole = |part: &str| part.trim().parse::<u32>().ok().map(f64::from);
            let parts: Vec<&str> = text.trim().trim_start_matches('+').split(':').collect();
            match parts.as_slice() {
                [hours, minutes] => Some(whole(hours)?.mul_add(3_600.0, whole(minutes)? * 60.0)),
                [hours, minutes, seconds] => {
                    let seconds = seconds.trim().parse::<f64>().ok()?;
                    Some(whole(minutes)?.mul_add(60.0, whole(hours)? * 3_600.0) + seconds)
                }
                _ => None,
            }
        }
        other => number_in(other),
    }
}

/// Whether a part with this `enabled` counts. What its template gives is a no
/// if it is empty, 0, `False` or `None`.
pub fn is_enabled(
    enabled: &str,
    home: &Arc<StateMachine>,
    variables: &Variables,
) -> HassResult<bool> {
    let given = Template::limited(enabled, home.clone()).value(variables)?;
    Ok(Value::from_serialize(given).is_true())
}

/// The same for a step of a run, which knows the states of the home.
pub fn is_step_enabled(
    enabled: &str,
    home: &Arc<StateMachine>,
    variables: &Variables,
) -> HassResult<bool> {
    let given = Template::new(enabled, home.clone()).value(variables)?;
    Ok(Value::from_serialize(given).is_true())
}

/// Whether the template `text` gives `true`, in upper or lower case.
pub fn is_true(text: &str, home: &Arc<StateMachine>, variables: &Variables) -> HassResult<bool> {
    let answer = Template::new(text, home.clone()).text(variables)?;
    Ok(answer.eq_ignore_ascii_case("true"))
}

/// The time an entity says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// Every day.
    Daily(time::Time),
    /// On the day on which the clock shows this date and this time.
    Once(OffsetDateTime),
    /// At this moment, whatever the clock shows then.
    At(OffsetDateTime),
}

/// The time that a helper for dates, an entity for a time of day or a sensor
/// with a time says.
///
/// # Upstream: `homeassistant/components/homeassistant/triggers/time.py`
///   (`update_entity_trigger`)
pub fn said_by(state: &State, home: &StateMachine) -> Option<Said> {
    let clock = home.clock();
    if state.domain == "sensor" {
        let class = state.attributes.get("device_class").and_then(Json::as_str);
        let moment = template::moment_in(&state.state, clock);
        return moment
            .filter(|_| matches!(class, Some("timestamp" | "uptime")))
            .map(Said::At);
    }
    if state.domain == "time" {
        return template::clock_time(&state.state).map(Said::Daily);
    }
    if state.domain != "input_datetime" {
        return None;
    }
    let has = |name: &str| state.attributes.get(name) == Some(&Json::Bool(true));
    let part = |name: &str| {
        let part = state.attributes.get(name).and_then(Json::as_u64)?;
        u8::try_from(part).ok()
    };
    let time = if has("has_time") {
        time::Time::from_hms(part("hour")?, part("minute")?, part("second")?).ok()?
    } else {
        time::Time::MIDNIGHT
    };
    if !has("has_date") {
        return has("has_time").then_some(Said::Daily(time));
    }
    let year = state.attributes.get("year").and_then(Json::as_i64)?;
    let month = time::Month::try_from(part("month")?).ok()?;
    let year = i32::try_from(year).ok()?;
    let date = time::Date::from_calendar_date(year, month, part("day")?).ok()?;
    let wall = time::PrimitiveDateTime::new(date, time);
    Some(Said::Once(wall.assume_offset(clock.offset_at(wall))))
}
