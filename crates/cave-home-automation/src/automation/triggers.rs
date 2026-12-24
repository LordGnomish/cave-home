// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Trigger definitions — port of
//! `homeassistant/components/homeassistant/triggers/*.py`.
//!
//! Phase 1 covers: state, event, `numeric_state`, template, time,
//! `time_pattern`, homeassistant (start/stop). How a trigger goes to work is
//! in `watch.rs`.
//!
//! # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/homeassistant/triggers/`

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::checks::is_same;
use crate::clock::{LAST_HOUR, LAST_MINUTE, Numbers, Times, Weekday, time_of_day};
use crate::error::{HassError, HassResult};
use crate::event_bus::Event;
use crate::num::{is_above, is_below};
use crate::state::{STATE_UNAVAILABLE, STATE_UNKNOWN, State};

/// Variants of a trigger declaration — the YAML the user writes maps
/// 1:1 to these variants.
///
/// Phase 1 covers the seven mandated platforms from `parity.manifest.toml`.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/components/homeassistant/triggers/`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "platform", rename_all = "snake_case")]
pub enum Trigger {
    /// Fire when the state of an entity transitions.
    ///
    /// # Upstream: `homeassistant/components/homeassistant/triggers/state.py`
    State {
        entity_id: String,
        #[serde(default)]
        from: Option<String>,
        #[serde(default)]
        to: Option<String>,
    },

    /// Fire on an event-bus event of the given type.
    ///
    /// # Upstream: `homeassistant/components/homeassistant/triggers/event.py`
    Event {
        event_type: String,
        #[serde(default)]
        event_data: Option<Value>,
    },

    /// Fire when a numeric state crosses a threshold.
    ///
    /// # Upstream: `homeassistant/components/homeassistant/triggers/numeric_state.py`
    NumericState {
        entity_id: String,
        #[serde(default)]
        above: Option<f64>,
        #[serde(default)]
        below: Option<f64>,
    },

    /// Fire when a template evaluates truthy.
    ///
    /// # Upstream: `homeassistant/components/homeassistant/triggers/template.py`
    Template { value_template: String },

    /// Fire every day when the clock of the home shows the time "HH:MM" or
    /// "HH:MM:SS".
    ///
    /// On a day on which the clocks leave this time out it does not come, and
    /// on one on which they show it twice it comes twice.
    ///
    /// # Upstream: `homeassistant/components/homeassistant/triggers/time.py`
    Time { at: String },

    /// The same on some days of the week.
    ///
    /// # Upstream: `homeassistant/components/homeassistant/triggers/time.py`
    Weekly { at: String, weekday: Vec<Weekday> },

    /// Fire in every second in which the hours, the minutes and the seconds
    /// match: a number, every nth (`/5`, counted from 0) or all of them (`*`).
    ///
    /// Of three units that are not all given, those below one that is are 0,
    /// and the others match always: `minutes: "/20"` is every twenty minutes,
    /// at the full minute.
    ///
    /// # Upstream: `homeassistant/components/homeassistant/triggers/time_pattern.py`
    TimePattern {
        #[serde(default)]
        hours: Option<String>,
        #[serde(default)]
        minutes: Option<String>,
        #[serde(default)]
        seconds: Option<String>,
    },

    /// Fire on Home Assistant start or shutdown.
    ///
    /// # Upstream: `homeassistant/components/homeassistant/triggers/homeassistant.py`
    Homeassistant {
        /// `"start"` or `"shutdown"`.
        event: String,
    },

    /// Fire when what a state, `numeric_state` or template trigger describes
    /// has lasted for `milliseconds` without a break, counted from the moment
    /// in which that trigger fires.
    ///
    /// This is `for` of Home Assistant. How a wait ends is told in `watch.rs`.
    ///
    /// # Upstream: `CONF_FOR` in `state.py` and `numeric_state.py` there, and in
    ///   `homeassistant/components/template/trigger.py`
    Lasting {
        trigger: Box<Self>,
        milliseconds: u64,
    },
}

impl Trigger {
    /// Subscribed event type for triggers that wire directly to the bus
    /// (state / event / `numeric_state` / template / homeassistant). The
    /// time-based triggers wait for the clock of the home — they return
    /// `None` here.
    #[must_use]
    pub fn subscribed_event_type(&self) -> Option<&'static str> {
        match self {
            Self::State { .. } | Self::NumericState { .. } | Self::Template { .. } => {
                Some(crate::event_bus::EVENT_STATE_CHANGED)
            }
            Self::Homeassistant { event } => match event.as_str() {
                "shutdown" => Some(crate::event_bus::EVENT_HASS_STOP),
                // "start", and any other value, subscribes to start.
                _ => Some(crate::event_bus::EVENT_HASS_START),
            },
            Self::Lasting { trigger, .. } => trigger.subscribed_event_type(),
            // `Event`: event_type is dynamic; engine matches manually.
            // The others: no event, but the clock.
            Self::Event { .. }
            | Self::Time { .. }
            | Self::Weekly { .. }
            | Self::TimePattern { .. } => None,
        }
    }

    /// Evaluate against an event — returns true when what the trigger
    /// describes holds. The state machine is needed for `numeric_state` and
    /// `template` evaluation; the time-based variants never match an
    /// event ([`matches_tick`](Self::matches_tick)).
    ///
    /// A `numeric_state` or `template` trigger holds for as long as the
    /// value is inside the limits or the template is true. That a rule starts
    /// only when this *becomes* so, and only when it has lasted, is the part
    /// of the engine, which watches each trigger.
    pub fn matches(
        &self,
        event: &Event,
        sm: Option<&std::sync::Arc<crate::state::StateMachine>>,
    ) -> HassResult<bool> {
        match self {
            Self::State {
                entity_id,
                from,
                to,
            } => Ok(state_trigger_matches(
                event,
                entity_id,
                from.as_deref(),
                to.as_deref(),
            )),
            Self::Event {
                event_type,
                event_data,
            } => {
                if &event.event_type != event_type {
                    return Ok(false);
                }
                if let Some(expected) = event_data {
                    return Ok(json_subset(expected, &event.data));
                }
                Ok(true)
            }
            Self::NumericState {
                entity_id,
                above,
                below,
            } => numeric_state_trigger_matches(event, sm, entity_id, *above, *below),
            Self::Template { value_template } => {
                let sm = sm.ok_or_else(|| {
                    HassError::TemplateError("template trigger needs state machine".into())
                })?;
                let tmpl = crate::template::Template::new(value_template, sm.clone());
                tmpl.render_bool(&serde_json::to_value(event).unwrap_or(Value::Null))
            }
            Self::Homeassistant { event: which } => Ok(event.event_type
                == match which.as_str() {
                    "shutdown" => crate::event_bus::EVENT_HASS_STOP,
                    _ => crate::event_bus::EVENT_HASS_START,
                }),
            Self::Time { .. } | Self::Weekly { .. } | Self::TimePattern { .. } => Ok(false),
            Self::Lasting { trigger, .. } => trigger.matches(event, sm),
        }
    }

    /// # Errors
    /// The trigger can never fire as it stands there.
    pub(crate) fn check(&self) -> HassResult<()> {
        match self {
            Self::Lasting { trigger, .. } => match &**trigger {
                Self::State { .. } | Self::NumericState { .. } | Self::Template { .. } => Ok(()),
                _ => Err(HassError::ConfigInvalid(
                    "only a state, a number or a template can last".into(),
                )),
            },
            other => other.moments().map(|_| ()),
        }
    }

    /// Whether the trigger fires in the second in which a clock shows `tick`.
    /// Never for one that does not go by the clock, or that goes by the sun.
    #[must_use]
    pub fn matches_tick(&self, tick: time::OffsetDateTime) -> bool {
        let times = self.times().ok().flatten();
        times.is_some_and(|times| times.contain(tick))
    }

    /// The times at which the trigger fires, `None` for one that does not go
    /// by the clock.
    ///
    /// # Errors
    /// What stands there is no time, or there is none like it.
    pub(crate) fn times(&self) -> HassResult<Option<Times>> {
        match self {
            Self::Time { at } => daily(at, &Weekday::ALL).map(Some),
            Self::Weekly { at, weekday } if weekday.is_empty() => Err(HassError::ConfigInvalid(
                format!("there is no day of the week for `{at}`"),
            )),
            Self::Weekly { at, weekday } => daily(at, weekday).map(Some),
            Self::TimePattern {
                hours,
                minutes,
                seconds,
            } => pattern(hours.as_deref(), minutes.as_deref(), seconds.as_deref()).map(Some),
            _ => Ok(None),
        }
    }
}

/// `at` on each of `days`.
fn daily(at: &str, days: &[Weekday]) -> HassResult<Times> {
    let time = time_of_day(at)
        .ok_or_else(|| HassError::ConfigInvalid(format!("`{at}` is no time of day")))?;
    Ok(Times::at(time, days))
}

/// The times of a `time_pattern` trigger. Units below one that is given are 0
/// (`async_attach_trigger` in `time_pattern.py` of release 2026.5.2).
fn pattern(hours: Option<&str>, minutes: Option<&str>, seconds: Option<&str>) -> HassResult<Times> {
    let minutes = minutes.or_else(|| hours.map(|_| "0"));
    let seconds = seconds.or_else(|| minutes.map(|_| "0"));
    if seconds.is_none() {
        let nothing = "a pattern needs hours, minutes or seconds";
        return Err(HassError::ConfigInvalid(nothing.into()));
    }
    let numbers = |unit: Option<&str>, name: &str, last: u8| {
        let pattern = unit.unwrap_or("*");
        Numbers::of_pattern(pattern, last).ok_or_else(|| {
            HassError::ConfigInvalid(format!("`{pattern}` is no pattern for the {name}"))
        })
    };
    Ok(Times::every_day(
        numbers(hours, "hours", LAST_HOUR)?,
        numbers(minutes, "minutes", LAST_MINUTE)?,
        numbers(seconds, "seconds", LAST_MINUTE)?,
    ))
}

/// `true` when `event` is a `state_changed` event about `entity_id`.
fn is_state_change_of(event: &Event, entity_id: &str) -> bool {
    event.event_type == crate::event_bus::EVENT_STATE_CHANGED
        && event
            .data
            .get("entity_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            == entity_id
}

/// The `state` string of the `old_state` / `new_state` object (`key`) in
/// a `state_changed` payload, if there is one.
fn payload_state<'a>(event: &'a Event, key: &str) -> Option<&'a str> {
    event
        .data
        .get(key)
        .and_then(|v| v.get("state"))
        .and_then(Value::as_str)
}

/// `state` platform: `event` is a state change of `entity_id` whose old
/// and new state strings satisfy the optional `from` / `to` filters.
///
/// With one of the filters it has to be the state that changed. Without
/// them a change of an attribute counts as well.
fn state_trigger_matches(
    event: &Event,
    entity_id: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> bool {
    if !is_state_change_of(event, entity_id) {
        return false;
    }
    let old = payload_state(event, "old_state");
    let new = payload_state(event, "new_state");
    if old == new && (from.is_some() || to.is_some()) {
        return false;
    }
    from.is_none_or(|want| old == Some(want)) && to.is_none_or(|want| new == Some(want))
}

/// `numeric_state` platform: `event` is a state change of `entity_id`
/// and the entity's numeric state lies strictly inside the configured
/// bounds. With neither bound set the trigger never fires.
///
/// The value comes from the state machine when one is given and knows
/// the entity, otherwise from the event's `new_state`. An entity that is
/// not there (`unavailable`, `unknown`) is inside no bounds; any other
/// value that is not numeric is a [`HassError::ConditionError`].
fn numeric_state_trigger_matches(
    event: &Event,
    sm: Option<&std::sync::Arc<crate::state::StateMachine>>,
    entity_id: &str,
    above: Option<f64>,
    below: Option<f64>,
) -> HassResult<bool> {
    if !is_state_change_of(event, entity_id) {
        return Ok(false);
    }
    if let Some(s) = sm.and_then(|sm| sm.get(entity_id)) {
        return is_within(entity_id, &s.state, above, below);
    }
    let state = payload_state(event, "new_state").ok_or_else(|| {
        HassError::ConditionError(format!("the new state of {entity_id} is not numeric"))
    })?;
    is_within(entity_id, state, above, below)
}

/// Whether `state`, that of `entity_id`, is a number strictly inside the
/// bounds; without a bound it never is. An entity that is not there,
/// `unavailable` or `unknown`, is inside no bounds. Anything else that is not a
/// number is an error.
///
/// # Upstream: `homeassistant/helpers/condition.py::async_numeric_state`
pub(crate) fn is_within(
    entity_id: &str,
    state: &str,
    above: Option<f64>,
    below: Option<f64>,
) -> HassResult<bool> {
    if matches!(state, STATE_UNAVAILABLE | STATE_UNKNOWN) {
        return Ok(false);
    }
    // The state itself is left out: this ends in the log.
    let value = state.parse::<f64>().map_err(|_| {
        HassError::ConditionError(format!("the state of {entity_id} is not numeric"))
    })?;
    Ok(above.is_none_or(|a| is_above(value, a))
        && below.is_none_or(|b| is_below(value, b))
        && (above.is_some() || below.is_some()))
}

/// Recursive "expected is a subset of actual" check for `event_data`
/// matching.
fn json_subset(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => e
            .iter()
            .all(|(k, ev)| a.get(k).is_some_and(|av| json_subset(ev, av))),
        (Value::Array(e), Value::Array(a)) => e
            .iter()
            .enumerate()
            .all(|(i, ev)| a.get(i).is_some_and(|av| json_subset(ev, av))),
        _ => expected == actual,
    }
}

/// Whether an event brings along what is `wanted` of its data. A list is
/// compared as a whole, but next to a block of names it says what can stand in
/// a list of the event.
///
/// # Upstream: `homeassistant/components/homeassistant/triggers/event.py`
///   (`event_data_items` and `event_data_schema`)
pub(super) fn fits(wanted: &Value, data: &Value) -> bool {
    fn may_be(wanted: &Value, data: &Value) -> bool {
        match (wanted, data) {
            (Value::Object(wanted), Value::Object(data)) => wanted
                .iter()
                .all(|(name, wanted)| data.get(name).is_some_and(|data| may_be(wanted, data))),
            (Value::Array(wanted), Value::Array(data)) => {
                let is_one = |item| wanted.iter().any(|wanted| may_be(wanted, item));
                data.iter().all(is_one)
            }
            _ => is_same(wanted, data),
        }
    }
    let Some(fields) = wanted.as_object() else {
        return true;
    };
    if fields.values().any(Value::is_object) {
        return may_be(wanted, data);
    }
    fields
        .iter()
        .all(|(name, wanted)| data.get(name).is_some_and(|data| is_same(wanted, data)))
}

/// Tiny helper used by the trigger engine to surface the entity state
/// from a `state_changed` event payload.
#[must_use]
pub fn event_new_state(event: &Event) -> Option<State> {
    event
        .data
        .get("new_state")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value::<State>(v.clone()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::Context;
    use crate::event_bus::{EVENT_STATE_CHANGED, EventOrigin};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn state_changed_event(entity_id: &str, old: Option<&str>, new: &str) -> Event {
        let payload = serde_json::json!({
            "entity_id": entity_id,
            "old_state": old.map(|s| serde_json::json!({"state": s})),
            "new_state": {"state": new},
        });
        Event::new(
            EVENT_STATE_CHANGED.into(),
            payload,
            EventOrigin::Local,
            Context::new(),
        )
    }

    /// Upstream-test: `tests/components/homeassistant/triggers/test_state.py::test_if_fires_on_entity_change`
    #[test]
    fn state_trigger_fires_on_change() -> TestResult {
        let t = Trigger::State {
            entity_id: "light.kitchen".into(),
            from: Some("off".into()),
            to: Some("on".into()),
        };
        let evt = state_changed_event("light.kitchen", Some("off"), "on");
        assert!(t.matches(&evt, None)?);
        let evt2 = state_changed_event("light.kitchen", Some("on"), "off");
        assert!(!t.matches(&evt2, None)?);
        Ok(())
    }

    /// Upstream-test: `tests/components/homeassistant/triggers/test_event.py::test_if_fires_on_event`
    #[test]
    fn event_trigger_fires_on_event_type() -> TestResult {
        let t = Trigger::Event {
            event_type: "doorbell_pressed".into(),
            event_data: None,
        };
        let evt = Event::new(
            "doorbell_pressed".into(),
            serde_json::json!({"front": true}),
            EventOrigin::Local,
            Context::new(),
        );
        assert!(t.matches(&evt, None)?);

        let t_with_data = Trigger::Event {
            event_type: "doorbell_pressed".into(),
            event_data: Some(serde_json::json!({"front": true})),
        };
        assert!(t_with_data.matches(&evt, None)?);

        let t_with_other = Trigger::Event {
            event_type: "doorbell_pressed".into(),
            event_data: Some(serde_json::json!({"front": false})),
        };
        assert!(!t_with_other.matches(&evt, None)?);
        Ok(())
    }

    /// Upstream-test: `tests/components/homeassistant/triggers/test_numeric_state.py::test_if_fires_on_entity_change_below`
    #[test]
    fn numeric_state_trigger_fires_when_crosses_threshold() -> TestResult {
        let t = Trigger::NumericState {
            entity_id: "sensor.temp".into(),
            above: Some(20.0),
            below: None,
        };
        let evt = serde_json::json!({
            "entity_id": "sensor.temp",
            "old_state": {"state": "10"},
            "new_state": {"state": "25"},
        });
        let event = Event::new(
            crate::event_bus::EVENT_STATE_CHANGED.into(),
            evt,
            crate::event_bus::EventOrigin::Local,
            Context::new(),
        );
        assert!(t.matches(&event, None)?);

        let t_below = Trigger::NumericState {
            entity_id: "sensor.temp".into(),
            above: None,
            below: Some(15.0),
        };
        assert!(!t_below.matches(&event, None)?);
        Ok(())
    }

    #[test]
    fn time_pattern_trigger_matches() -> TestResult {
        let t = Trigger::TimePattern {
            hours: Some("*/2".into()),
            minutes: Some("0".into()),
            seconds: Some("0".into()),
        };
        let at_even = time::OffsetDateTime::from_unix_timestamp(0)? + time::Duration::hours(4);
        assert!(t.matches_tick(at_even));
        let at_odd = time::OffsetDateTime::from_unix_timestamp(0)? + time::Duration::hours(3);
        assert!(!t.matches_tick(at_odd));
        Ok(())
    }

    #[test]
    fn is_state_change_of_checks_event_type_and_entity() {
        let evt = state_changed_event("light.kitchen", Some("off"), "on");
        assert!(is_state_change_of(&evt, "light.kitchen"));
        assert!(!is_state_change_of(&evt, "light.hall"));
        let other = Event::new(
            "doorbell_pressed".into(),
            serde_json::json!({"entity_id": "light.kitchen"}),
            EventOrigin::Local,
            Context::new(),
        );
        assert!(!is_state_change_of(&other, "light.kitchen"));
    }

    #[test]
    fn payload_state_reads_old_and_new_state() {
        let evt = state_changed_event("light.kitchen", Some("off"), "on");
        assert_eq!(payload_state(&evt, "old_state"), Some("off"));
        assert_eq!(payload_state(&evt, "new_state"), Some("on"));
        let first = state_changed_event("light.kitchen", None, "on");
        assert_eq!(payload_state(&first, "old_state"), None);
        assert_eq!(payload_state(&first, "no_such_key"), None);
    }

    #[test]
    fn state_trigger_matches_applies_from_and_to_filters() {
        let evt = state_changed_event("light.kitchen", Some("off"), "on");
        assert!(state_trigger_matches(&evt, "light.kitchen", None, None));
        assert!(state_trigger_matches(
            &evt,
            "light.kitchen",
            Some("off"),
            Some("on")
        ));
        assert!(!state_trigger_matches(
            &evt,
            "light.kitchen",
            Some("on"),
            None
        ));
        assert!(!state_trigger_matches(
            &evt,
            "light.kitchen",
            None,
            Some("off")
        ));
        assert!(!state_trigger_matches(&evt, "light.hall", None, None));
        // A first report has no old state, so a `from` filter cannot match.
        let first = state_changed_event("light.kitchen", None, "on");
        assert!(!state_trigger_matches(
            &first,
            "light.kitchen",
            Some("off"),
            None
        ));
        assert!(state_trigger_matches(
            &first,
            "light.kitchen",
            None,
            Some("on")
        ));
    }

    #[test]
    fn numeric_state_trigger_matches_checks_strict_bounds() -> TestResult {
        let evt = state_changed_event("sensor.temp", Some("10"), "25");
        let check = |entity: &str, above, below| {
            numeric_state_trigger_matches(&evt, None, entity, above, below)
        };
        assert!(check("sensor.temp", Some(20.0), None)?);
        assert!(check("sensor.temp", Some(20.0), Some(30.0))?);
        // Both bounds are strict.
        assert!(!check("sensor.temp", Some(25.0), None)?);
        assert!(!check("sensor.temp", None, Some(25.0))?);
        // Without any bound the trigger never fires.
        assert!(!check("sensor.temp", None, None)?);
        // Another entity's change is not a match (and not an error).
        assert!(!check("sensor.other", Some(20.0), None)?);
        Ok(())
    }

    #[test]
    fn numeric_state_trigger_matches_handles_non_numeric_and_nan() -> TestResult {
        let bad = state_changed_event("sensor.temp", Some("10"), "warm");
        assert!(matches!(
            numeric_state_trigger_matches(&bad, None, "sensor.temp", Some(20.0), None),
            Err(HassError::ConditionError(_))
        ));
        // "NaN" parses as a number but is neither above nor below anything.
        let nan = state_changed_event("sensor.temp", Some("10"), "NaN");
        assert!(!numeric_state_trigger_matches(
            &nan,
            None,
            "sensor.temp",
            Some(20.0),
            None
        )?);
        assert!(!numeric_state_trigger_matches(
            &nan,
            None,
            "sensor.temp",
            None,
            Some(20.0)
        )?);
        Ok(())
    }

    #[test]
    fn numeric_state_trigger_prefers_the_state_machine_value() -> TestResult {
        let bus = std::sync::Arc::new(crate::event_bus::InMemoryEventBus::new());
        let sm = std::sync::Arc::new(crate::state::StateMachine::new(bus));
        sm.async_set(
            "sensor.temp",
            "5",
            std::collections::BTreeMap::new(),
            false,
            None,
        )?;
        // The payload says 25, the state machine says 5: the latter wins.
        let evt = state_changed_event("sensor.temp", Some("10"), "25");
        assert!(!numeric_state_trigger_matches(
            &evt,
            Some(&sm),
            "sensor.temp",
            Some(20.0),
            None
        )?);
        assert!(numeric_state_trigger_matches(
            &evt,
            Some(&sm),
            "sensor.temp",
            None,
            Some(20.0)
        )?);
        Ok(())
    }

    #[test]
    fn homeassistant_trigger_subscribes_to_start_unless_shutdown() {
        let subscribed = |event: &str| {
            Trigger::Homeassistant {
                event: event.into(),
            }
            .subscribed_event_type()
        };
        assert_eq!(
            subscribed("start"),
            Some(crate::event_bus::EVENT_HASS_START)
        );
        assert_eq!(
            subscribed("shutdown"),
            Some(crate::event_bus::EVENT_HASS_STOP)
        );
        assert_eq!(
            subscribed("other"),
            Some(crate::event_bus::EVENT_HASS_START)
        );
        let event = Trigger::Event {
            event_type: "doorbell_pressed".into(),
            event_data: None,
        };
        assert_eq!(event.subscribed_event_type(), None);
        let time = Trigger::Time { at: "07:00".into() };
        assert_eq!(time.subscribed_event_type(), None);
    }
}
