// SPDX-License-Identifier: Apache-2.0
//! Rules that start each other by way of a device.
//!
//! Two rules make one lamp follow another, and two more the other way around.
//! Somebody presses twice, or the lamps begin in different states, and from
//! then on each answer of a lamp starts the next rule, for ever. In Home
//! Assistant, release 2026.5.2, nothing ends that.
//!
//! Here such a rule rests for a while. What counts are starts by an entity that
//! a rule has just switched, or by a rule: a knob or a meter starts a rule as
//! often as it likes.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use minijinja::value::Value;
use parking_lot::Mutex;
use serde_json::{Map, Value as Json};

use crate::state::StateMachine;
use crate::template::Variables;

/// So many starts by what rules have switched, in this time, are a circle.
const MOST: usize = 20;
const SPAN: Duration = Duration::from_secs(10);
/// How long a rule rests then.
const REST: Duration = Duration::from_secs(60);

/// What rules have switched, and when, by how long the clock has been running.
#[derive(Default)]
pub struct Switched(Mutex<HashMap<String, Duration>>);

impl Switched {
    /// A rule calls an action with `data`.
    pub fn note(&self, home: &StateMachine, data: &Map<String, Json>) {
        let ids = |name: &str| -> Vec<&str> {
            match data.get(name) {
                Some(Json::String(id)) => vec![id.as_str()],
                Some(Json::Array(ids)) => ids.iter().filter_map(Json::as_str).collect(),
                _ => Vec::new(),
            }
        };
        let (rooms, devices) = (ids("area_id"), ids("device_id"));
        let mut entities = Vec::new();
        entities.extend(ids("entity_id").into_iter().map(str::to_owned));
        if let Some(places) = home
            .places()
            .filter(|_| !rooms.is_empty() || !devices.is_empty())
        {
            let is_one = |all: &[&str], id: &Option<String>| {
                id.as_ref().is_some_and(|id| all.contains(&id.as_str()))
            };
            for entity in places.entities() {
                let device = entity.device_id.as_deref().and_then(|id| places.device(id));
                let of_room = is_one(&rooms, &entity.area_id)
                    || (entity.area_id.is_none()
                        && device.is_some_and(|device| is_one(&rooms, &device.area_id)));
                if of_room || is_one(&devices, &entity.device_id) {
                    entities.push(entity.entity_id);
                }
            }
        }
        let now = home.clock().running();
        let mut switched = self.0.lock();
        switched.retain(|_, at| now.saturating_sub(*at) < SPAN);
        switched.extend(entities.into_iter().map(|id| (id, now)));
        drop(switched);
    }

    fn has(&self, entity_id: &str, now: Duration) -> bool {
        let at = self.0.lock().get(entity_id).copied();
        at.is_some_and(|at| now.saturating_sub(at) < SPAN)
    }
}

/// The last starts of a rule.
#[derive(Default)]
pub struct Starts(Mutex<Last>);

#[derive(Default)]
struct Last {
    starts: VecDeque<Duration>,
    rests_until: Option<Duration>,
}

impl Starts {
    /// Whether the rule rests, and is not started by what `variables` say about
    /// the trigger. It counts that start if not.
    pub fn is_resting(&self, rule: &str, home: &StateMachine, variables: &Variables) -> bool {
        let now = home.clock().running();
        let mut last = self.0.lock();
        if last.rests_until.is_some_and(|until| now < until) {
            return true;
        }
        let by = variables.get("trigger").and_then(entity_in);
        let is_switched =
            |id: &String| id.starts_with("automation.") || home.switched().has(id, now);
        let Some(by) = by.filter(is_switched) else {
            return false;
        };
        last.rests_until = None;
        last.starts.retain(|at| now.saturating_sub(*at) < SPAN);
        last.starts.push_back(now);
        if last.starts.len() <= MOST {
            return false;
        }
        last.starts.clear();
        last.rests_until = Some(now.saturating_add(REST));
        drop(last);
        tracing::warn!(
            target: "cave_home_automation::engine",
            automation = %rule,
            entity = %by,
            "this automation is started again and again by something that automations switch \
             themselves; it rests for a minute — have it look first whether there is still \
             something to do"
        );
        true
    }
}

/// The entity that has started a rule.
fn entity_in(trigger: &Value) -> Option<String> {
    let text = |value: Value| value.as_str().map(str::to_owned);
    let own = trigger.get_attr("entity_id").ok().and_then(text);
    own.or_else(|| {
        let data = trigger
            .get_attr("event")
            .and_then(|e| e.get_attr("data"))
            .ok()?;
        text(data.get_attr("entity_id").ok()?)
    })
}
