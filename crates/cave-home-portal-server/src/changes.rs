// SPDX-License-Identifier: Apache-2.0
//! Since when each device is as it is.
//!
//! The home knows since when it has been told of a state. After a start it is
//! told of all of them, and of one again when a device has power again. Nobody
//! has changed anything then. So this remembers what every device has said, and
//! a change is that it says something else.

use cave_home_hub::{Event, State};
use cave_home_portal::alarm::{Danger, NO_DANGER};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use time::OffsetDateTime;

/// What every device has said last, by its id.
#[derive(Default)]
pub struct Changes(Mutex<HashMap<String, Said>>);

struct Said {
    state: String,
    /// `None` as long as it is what the device said first.
    since: Option<OffsetDateTime>,
    /// What a sensor has noticed that is dangerous. A smoke detector that does
    /// not answer any more has not said that it is over.
    danger: Option<Danger>,
}

/// What the sensor `id` that says `state` has noticed, if that is dangerous.
/// `says` has its attributes.
fn danger<'a>(id: &str, state: &str, says: impl Fn(&str) -> Option<&'a Value>) -> Option<Danger> {
    let is_on = state == "on" && id.starts_with("binary_sensor.");
    let is_none = says(NO_DANGER) == Some(&Value::Bool(false));
    let class = says("device_class")?.as_str()?;
    Danger::of_class(class).filter(|_| is_on && !is_none)
}

/// What a device has not said itself, in the words of the home: nobody knows how
/// it is, or it does not answer.
const NOTHING: [&str; 3] = ["", "unknown", "unavailable"];

impl Changes {
    /// Begin with what the devices have said before anybody was listening.
    pub fn begin(&self, states: &[State]) {
        let mut said = self.0.lock();
        for state in states {
            if !NOTHING.contains(&&*state.state) {
                let first = Said {
                    state: state.state.clone(),
                    since: None,
                    danger: danger(&state.entity_id, &state.state, |name| {
                        state.attributes.get(name)
                    }),
                };
                said.entry(state.entity_id.clone()).or_insert(first);
            }
        }
    }

    /// Take a `state_changed` event of the home. This is called on the thread of
    /// whoever changes something.
    pub fn hear(&self, event: &Event) {
        let Some(id) = event.data["entity_id"].as_str() else {
            return;
        };
        let mut said = self.0.lock();
        let Some(state) = event.data["new_state"]["state"].as_str() else {
            // The device has left the home.
            said.remove(id);
            return;
        };
        if NOTHING.contains(&state) {
            return;
        }
        let says = &event.data["new_state"]["attributes"];
        let danger = danger(id, state, |name| says.get(name));
        match said.get_mut(id) {
            Some(before) if before.state == state => before.danger = danger,
            Some(before) => {
                before.danger = danger;
                state.clone_into(&mut before.state);
                before.since = Some(event.time_fired);
            }
            None => {
                let first = Said {
                    state: state.to_owned(),
                    since: None,
                    danger,
                };
                said.insert(id.to_owned(), first);
            }
        }
    }

    /// Since when the device `id` is as it is, `None` if it has been that since
    /// before the home was started, or nobody knows.
    pub fn since(&self, id: &str) -> Option<OffsetDateTime> {
        self.0.lock().get(id)?.since
    }

    /// Whether the device `id` has said anything since the home was started.
    pub fn has_heard(&self, id: &str) -> bool {
        self.0.lock().contains_key(id)
    }

    /// The sensors that have noticed a danger and have not said that it is over,
    /// in the order of their ids.
    pub fn dangers(&self) -> Vec<(String, Danger)> {
        let said = self.0.lock();
        let dangers = said
            .iter()
            .filter_map(|(id, said)| Some((id.clone(), said.danger?)));
        let mut dangers: Vec<_> = dangers.collect();
        drop(said);
        dangers.sort_unstable();
        dangers
    }
}

#[cfg(test)]
mod tests {
    use super::Changes;
    use crate::testing::TestResult;
    use cave_home_hub::{Attributes, Context, Event, EventOrigin, State};
    use cave_home_portal::alarm::Danger;
    use serde_json::{Value, json};
    use time::OffsetDateTime;

    /// `id` says that it is `state`, or leaves the home. Returns when that was.
    fn says(changes: &Changes, id: &str, state: Option<&str>) -> OffsetDateTime {
        let state = state.map_or(Value::Null, |state| json!({ "state": state }));
        let data = json!({ "entity_id": id, "new_state": state });
        let name = "state_changed".to_owned();
        let event = Event::new(name, data, EventOrigin::Local, Context::new());
        changes.hear(&event);
        event.time_fired
    }

    #[test]
    fn a_device_has_changed_when_it_says_something_else() {
        let changes = Changes::default();
        assert_eq!(changes.since("light.a"), None);
        for state in [
            "unavailable",
            "on",
            "unavailable",
            "on",
            "unknown",
            "",
            "on",
        ] {
            says(&changes, "light.a", Some(state));
            assert_eq!(changes.since("light.a"), None, "{state}");
        }
        let off = says(&changes, "light.a", Some("off"));
        for state in ["off", "unavailable", "off", "unknown"] {
            says(&changes, "light.a", Some(state));
            assert_eq!(changes.since("light.a"), Some(off), "{state}");
        }
        // It was switched while nobody heard it.
        let on = says(&changes, "light.a", Some("on"));
        assert_eq!(changes.since("light.a"), Some(on));
        assert_eq!(changes.since("light.b"), None);
        // One that comes back is a new one.
        says(&changes, "light.a", None);
        assert_eq!(changes.since("light.a"), None);
        says(&changes, "light.a", Some("off"));
        assert_eq!(changes.since("light.a"), None);
    }

    /// A sensor may say what it is for after it has said that it is on.
    #[test]
    fn a_danger_goes_by_what_the_sensor_says_last() {
        let changes = Changes::default();
        let id = "binary_sensor.a";
        let hear = |state: &str, class: Value| {
            let says = json!({ "state": state, "attributes": { "device_class": class } });
            let data = json!({ "entity_id": id, "new_state": says });
            let name = "state_changed".to_owned();
            let event = Event::new(name, data, EventOrigin::Local, Context::new());
            changes.hear(&event);
            changes.dangers()
        };
        assert_eq!(hear("on", Value::Null), []);
        let smoke = [(id.to_owned(), Danger::Smoke)];
        assert_eq!(hear("on", json!("smoke")), smoke);
        assert_eq!(hear("unavailable", Value::Null), smoke);
        assert_eq!(hear("on", json!("motion")), []);
        assert_eq!(hear("on", json!("smoke")), smoke);
        assert_eq!(hear("off", json!("smoke")), []);
    }

    /// The home may have begun before the Portal, and a device may say something
    /// while that begins.
    #[test]
    fn what_was_said_before_is_no_change() -> TestResult {
        let changes = Changes::default();
        says(&changes, "light.a", Some("on"));
        let off = says(&changes, "light.a", Some("off"));
        let state = |id, state| State::new(id, state, Attributes::new(), None);
        changes.begin(&[
            state("light.a", "on")?,
            state("light.b", "on")?,
            state("light.c", "unavailable")?,
        ]);
        assert_eq!(changes.since("light.a"), Some(off));
        assert_eq!(changes.since("light.b"), None);
        let b = says(&changes, "light.b", Some("off"));
        assert_eq!(changes.since("light.b"), Some(b));
        says(&changes, "light.c", Some("on"));
        assert_eq!(changes.since("light.c"), None);
        Ok(())
    }
}
