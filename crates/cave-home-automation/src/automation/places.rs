// SPDX-License-Identifier: Apache-2.0
//! Rules by the sun and by where somebody is.
//!
//! # The sun
//!
//! Wherever a rule names a time of day it can name the sun: `sun:sunset`,
//! `sun:sunrise+00:30:00` (`SunTime` in `clock/moments.rs`). A trigger with that
//! is `trigger: sun` of Home Assistant, a condition `condition: sun`.
//!
//! # Zones
//!
//! Who watches over the zones of a home says on its bus when somebody comes
//! into one ([`EVENT_ZONE_ENTERED`]) or goes out of it ([`EVENT_ZONE_LEFT`]),
//! with the ids of both as `entity_id` and `zone`. A trigger for that is
//! `trigger: zone` of Home Assistant. A condition looks at the states:
//! [`ConditionStateValue::Inside`].

use serde_json::Value;
use time::{Date, Duration, OffsetDateTime};

use crate::automation::conditions::{Condition, ConditionStateValue};
use crate::automation::plan::{At, Check, Plan, PlannedTrigger, Rounds, Step, StepKind, Watched};
use crate::automation::triggers::Trigger;
use crate::clock::{Clock, Horizon, Moments, SunTime};
use crate::error::{HassError, HassResult};
use crate::place::{Circle, Place};
use crate::state::{STATE_UNAVAILABLE, STATE_UNKNOWN, State, StateMachine};
use crate::sun::{self, SunEvent};

/// Somebody has come into a zone.
pub const EVENT_ZONE_ENTERED: &str = "zone_entered";
/// Somebody has gone out of a zone.
pub const EVENT_ZONE_LEFT: &str = "zone_left";

/// The event for somebody who comes into a zone, or has left it.
pub(crate) const fn zone_event(is_left: bool) -> &'static str {
    if is_left {
        EVENT_ZONE_LEFT
    } else {
        EVENT_ZONE_ENTERED
    }
}

/// The zone around the home.
pub const ZONE_HOME: &str = "zone.home";

fn no_place() -> HassError {
    HassError::msg(
        "this rule needs to know where your home is, and your home does not know that — give it \
         its latitude and longitude",
    )
}

impl Trigger {
    /// When the trigger fires, `None` for one that does not go by the clock or
    /// the sun.
    ///
    /// # Errors
    /// What stands there is no time, or there is none like it.
    pub(crate) fn moments(&self) -> HassResult<Option<Moments>> {
        if let Self::Time { at } = self {
            if let Some(time) = SunTime::from_text(at) {
                return Ok(Some(Moments::BySun(time)));
            }
        }
        Ok(self.times()?.map(Moments::from))
    }
}

/// Whether the home of `sm` knows what `plan` has to know about places,
/// wherever in the plan that is.
///
/// What a template says is not known before it is asked, and neither is whether a
/// part counts that has a template for that: it is looked at as if it did.
///
/// # Errors
/// It does not know where it is.
pub(super) fn can_be_followed(plan: &Plan, sm: &StateMachine) -> HassResult<()> {
    can_fire(&plan.triggers, sm)?;
    can_be_answered(&plan.conditions, sm)?;
    can_be_done(&plan.steps, sm)
}

fn can_fire(triggers: &[PlannedTrigger], sm: &StateMachine) -> HassResult<()> {
    for trigger in triggers {
        match &trigger.watched {
            Watched::Time { at, .. } => {
                for at in at {
                    if let At::Text(text) = at {
                        needs_the_sun(Some(text), sm)?;
                    }
                }
            }
            Watched::Zone { zone, .. } => needs_the_zone(zone, sm)?,
            Watched::Event {
                event_types,
                event_data: Some(data),
                ..
            } if event_types.iter().any(|one| is_of_a_zone(one)) => {
                if let Some(zone) = data.get("zone").and_then(Value::as_str) {
                    needs_the_zone(zone, sm)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn is_of_a_zone(event_type: &str) -> bool {
    [EVENT_ZONE_ENTERED, EVENT_ZONE_LEFT].contains(&event_type)
}

fn can_be_answered(checks: &[Check], sm: &StateMachine) -> HassResult<()> {
    for check in checks {
        match check {
            Check::Simple(condition) => is_known(condition, sm)?,
            Check::And(checks) | Check::Or(checks) | Check::Not(checks) => {
                can_be_answered(checks, sm)?;
            }
            Check::Enabled { check, .. } => can_be_answered(std::slice::from_ref(check), sm)?,
            Check::State { .. }
            | Check::NumericState { .. }
            | Check::Time { .. }
            | Check::Trigger(_)
            | Check::Entities { .. } => {}
        }
    }
    Ok(())
}

fn is_known(condition: &Condition, sm: &StateMachine) -> HassResult<()> {
    match condition {
        Condition::Time { after, before } => {
            needs_the_sun(after.as_deref(), sm)?;
            needs_the_sun(before.as_deref(), sm)
        }
        Condition::State {
            state: ConditionStateValue::Inside { inside },
            ..
        } => inside.iter().try_for_each(|zone| needs_the_zone(zone, sm)),
        Condition::And { conditions }
        | Condition::Or { conditions }
        | Condition::Not { conditions } => {
            let mut conditions = conditions.iter();
            conditions.try_for_each(|condition| is_known(condition, sm))
        }
        _ => Ok(()),
    }
}

fn can_be_done(steps: &[Step], sm: &StateMachine) -> HassResult<()> {
    for step in steps {
        match &step.kind {
            StepKind::Check(check) => can_be_answered(std::slice::from_ref(check), sm)?,
            StepKind::WaitForTrigger { triggers, .. } => can_fire(triggers, sm)?,
            StepKind::Repeat { rounds, steps } => {
                if let Rounds::While(checks) | Rounds::Until(checks) = rounds {
                    can_be_answered(checks, sm)?;
                }
                can_be_done(steps, sm)?;
            }
            StepKind::Choose { options, default } => {
                for option in options {
                    can_be_answered(&option.conditions, sm)?;
                    can_be_done(&option.steps, sm)?;
                }
                can_be_done(default, sm)?;
            }
            StepKind::If {
                conditions,
                then,
                otherwise,
            } => {
                can_be_answered(conditions, sm)?;
                can_be_done(then, sm)?;
                can_be_done(otherwise, sm)?;
            }
            StepKind::Parallel(branches) => {
                for steps in branches {
                    can_be_done(steps, sm)?;
                }
            }
            StepKind::Sequence(steps) => can_be_done(steps, sm)?,
            StepKind::Call { .. }
            | StepKind::Scene(_)
            | StepKind::Delay(_)
            | StepKind::WaitTemplate { .. }
            | StepKind::Variables(_)
            | StepKind::Event { .. }
            | StepKind::Stop { .. } => {}
        }
    }
    Ok(())
}

fn needs_the_sun(time: Option<&str>, sm: &StateMachine) -> HassResult<()> {
    if time.and_then(SunTime::from_text).is_some() && sm.clock().place().is_none() {
        return Err(no_place());
    }
    Ok(())
}

/// The zone around the home needs the place of the home. Any other zone has
/// one of its own, and can come later.
fn needs_the_zone(zone: &str, sm: &StateMachine) -> HassResult<()> {
    let state = sm.get(zone);
    if state.as_ref().and_then(circle).is_some() {
        return Ok(());
    }
    if zone == ZONE_HOME && sm.clock().place().is_none() {
        return Err(no_place());
    }
    if state.is_none() {
        tracing::warn!(
            target: "cave_home_automation::engine",
            "a rule names `{zone}`, and there is no such zone in your home yet — check the name"
        );
    }
    Ok(())
}

/// Whether `condition: sun` with these two bounds is met at `now`, or `None`
/// if neither of them has to do with the sun.
///
/// What counts are the sunrise and the sunset of today. So `after: sunset`
/// alone holds until midnight, and `after: sunset` with `before: sunrise` for
/// the whole night.
///
/// # A day without them
///
/// In the far north and south there are days on which the sun does not rise or
/// not set. A bound that is not there today is not met, neither by `after` nor
/// by `before`. The night, `after: sunset` with `before: sunrise`, is then what
/// is left of it: all day if the sun is below the horizon at noon as well. In Home
/// Assistant it is no then (`components/sun/condition.py`), also at noon in the
/// polar night.
///
/// # Errors
/// The home does not know where it is, or one of the bounds is a time of day.
pub(super) fn is_met_by_the_sun(
    clock: &Clock,
    now: OffsetDateTime,
    after: Option<&str>,
    before: Option<&str>,
) -> HassResult<Option<bool>> {
    let after_sun = after.and_then(SunTime::from_text);
    let before_sun = before.and_then(SunTime::from_text);
    if after_sun.is_none() && before_sun.is_none() {
        return Ok(None);
    }
    if after.is_some() != after_sun.is_some() || before.is_some() != before_sun.is_some() {
        let mixed = "a time of day and the sun do not go together in one condition";
        return Err(HassError::ConditionError(mixed.into()));
    }
    let place = clock.place().ok_or_else(no_place)?;
    // In the middle of the Pacific there are islands whose clocks are a day
    // ahead of the sun. Home Assistant takes tomorrow's sunset for that of
    // today there.
    let clocks = f64::from(now.offset().whole_seconds()) / 3600.0;
    let ahead = clocks - place.longitude() / 15.0;
    let is_a_day_ahead = ahead > 12.0;
    let today = now.date();
    let day = today - Duration::days(is_a_day_ahead.into());
    let on = |event: SunEvent| {
        let found = sun::on(event, day, &place)?;
        // In the far west of a time zone that is the one of yesterday.
        if clock.show(found).date() < today {
            sun::on(event, day + Duration::DAY, &place)
        } else {
            Some(found)
        }
    };
    let moment = |time: SunTime| on(time.horizon.event()).map(|found| found + time.offset);
    if let (Some(dusk), Some(dawn)) = (after_sun, before_sun) {
        if (dusk.horizon, dawn.horizon) == (Horizon::Sunset, Horizon::Sunrise) {
            return Ok(Some(match (moment(dusk), moment(dawn)) {
                (None, None) => !is_day(day, &place),
                (dusk, dawn) => {
                    dawn.is_some_and(|dawn| now < dawn) || dusk.is_some_and(|dusk| now > dusk)
                }
            }));
        }
    }
    let is_after = after_sun.is_none_or(|time| moment(time).is_some_and(|found| now >= found));
    let is_before = before_sun.is_none_or(|time| moment(time).is_some_and(|found| now <= found));
    Ok(Some(is_after && is_before))
}

/// Whether the sun is up at noon of `day`: on a day without a sunrise and a
/// sunset it is up all day then, and otherwise not at all.
fn is_day(day: Date, place: &Place) -> bool {
    let noon = sun::on(SunEvent::Noon, day, place);
    noon.is_some_and(|noon| sun::position(noon, place).elevation > 0.0)
}

/// The circle of a zone, if `state` is one that knows where it is.
fn circle(state: &State) -> Option<Circle> {
    let number = |name: &str| state.attributes.get(name)?.as_f64();
    Some(Circle {
        latitude: number("latitude")?,
        longitude: number("longitude")?,
        radius: number("radius")?,
    })
}

/// Whether `entity_id` is in one of `zones` (`condition: zone`).
///
/// # Errors
/// It is in none of them, and there is one for which that cannot be told.
pub(super) fn is_inside(entity_id: &str, zones: &[String], sm: &StateMachine) -> HassResult<bool> {
    let mut trouble = None;
    for zone in zones {
        match is_in(entity_id, zone, sm) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(why) => trouble = trouble.or(Some(why)),
        }
    }
    trouble.map_or(Ok(false), |why| Err(HassError::ConditionError(why)))
}

/// # Upstream: `homeassistant/components/zone/condition.py::zone`
fn is_in(entity_id: &str, zone: &str, sm: &StateMachine) -> Result<bool, String> {
    let zone_state = sm
        .get(zone)
        .ok_or_else(|| format!("there is no `{zone}`"))?;
    let state = sm
        .get(entity_id)
        .ok_or_else(|| format!("there is no `{entity_id}`"))?;
    let is_silent = |state: &State| [STATE_UNAVAILABLE, STATE_UNKNOWN].contains(&&*state.state);
    if is_silent(&state) || zone_state.state == STATE_UNAVAILABLE {
        return Ok(false);
    }
    // Somebody who watches over the zones says in which of them they are. Who is at home
    // and in no zone is known by the network, and is on the map where the home is.
    if matches!(&*state.domain, "person" | "device_tracker") {
        let zones = state.attributes.get("in_zones").and_then(Value::as_array);
        if let Some(zones) = zones.filter(|zones| !zones.is_empty() || state.state != "home") {
            return Ok(zones.iter().any(|one| one == zone));
        }
    }
    let number = |name: &str| state.attributes.get(name).and_then(Value::as_f64);
    let point = number("latitude").zip(number("longitude"));
    let point = point.ok_or_else(|| format!("nobody knows where `{entity_id}` is on the map"))?;
    let circle =
        circle(&zone_state).ok_or_else(|| format!("nobody knows where `{zone}` is on the map"))?;
    let accuracy = number("gps_accuracy").unwrap_or(0.0);
    Ok(circle.distance_inside(point, accuracy).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_bus::InMemoryEventBus;
    use serde_json::json;
    use std::sync::Arc;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn put(sm: &StateMachine, id: &str, state: &str, attributes: &Value) -> TestResult {
        let attributes = serde_json::from_value(attributes.clone())?;
        sm.async_set(id, state, attributes, false, None)?;
        Ok(())
    }

    fn inside(sm: &Arc<StateMachine>, entity_id: &str, zones: &[&str]) -> Result<bool, String> {
        let condition = Condition::State {
            entity_id: entity_id.into(),
            state: ConditionStateValue::Inside {
                inside: zones.iter().map(|zone| (*zone).to_owned()).collect(),
            },
        };
        condition.evaluate(sm).map_err(|error| error.to_string())
    }

    #[test]
    fn who_is_in_a_zone() -> TestResult {
        let sm = Arc::new(StateMachine::new(Arc::new(InMemoryEventBus::new())));
        let zone = |latitude: f64| json!({"latitude": latitude, "longitude": 0.0, "radius": 100});
        put(&sm, "zone.school", "0", &zone(1.0))?;
        put(&sm, "zone.work", "0", &zone(2.0))?;
        put(&sm, "zone.gone", "unavailable", &json!({}))?;
        put(&sm, "zone.home", "0", &json!({"radius": 100}))?;
        let there = json!({"latitude": 1.0, "longitude": 0.0});
        put(&sm, "person.a", "School", &there)?;
        put(&sm, "person.b", "home", &json!({}))?;
        put(&sm, "person.c", "unknown", &json!({}))?;
        let near = json!({"latitude": 1.001, "longitude": 0.0, "gps_accuracy": 50});
        put(&sm, "person.d", "not_home", &near)?;
        for (who, zones, expected) in [
            ("person.a", &["zone.school"][..], Ok(true)),
            ("person.a", &["zone.work"], Ok(false)),
            ("person.a", &["zone.work", "zone.school"], Ok(true)),
            ("person.a", &["zone.gone"], Ok(false)),
            ("person.a", &["zone.none", "zone.school"], Ok(true)),
            ("person.a", &["zone.none"], Err("there is no `zone.none`")),
            (
                "person.a",
                &["zone.home"],
                Err("nobody knows where `zone.home` is on the map"),
            ),
            (
                "person.b",
                &["zone.school"],
                Err("nobody knows where `person.b` is on the map"),
            ),
            ("person.c", &["zone.school"], Ok(false)),
            ("person.d", &["zone.school"], Ok(true)),
            ("person.e", &["zone.school"], Err("there is no `person.e`")),
        ] {
            let expected = expected.map_err(|why| format!("condition error: {why}"));
            assert_eq!(inside(&sm, who, zones), expected, "{who} {zones:?}");
        }
        Ok(())
    }

    #[test]
    fn a_time_of_day_and_the_sun_are_no_window() {
        let sm = Arc::new(StateMachine::new(Arc::new(InMemoryEventBus::new())));
        let mixed = Condition::Time {
            after: Some("sun:sunset".into()),
            before: Some("23:00".into()),
        };
        assert!(mixed.evaluate(&sm).is_err());
    }
}
