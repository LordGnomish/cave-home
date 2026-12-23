// SPDX-License-Identifier: Apache-2.0
//! What evcc says about itself, put together from its messages.
//!
//! Over its WebSocket evcc first sends everything it knows and then every
//! change, each as an object whose keys are paths: `pvPower`, `grid`, or
//! `loadpoints.0.chargePower`, where the charge points are counted from 0. An
//! object is laid over the one that was there, anything else takes its place.
//! `/api/state` has the same as one object with a list of charge points; older
//! versions have that in `result`.

use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// More charge points than any house has.
const MOST_LOADPOINTS: usize = 32;

/// What of the state the home looks at. There is a lot more, forecasts and
/// settings, and it is let go at once.
const WANTED: [&str; 9] = [
    "battery",
    "batteryEnergy",
    "batteryPower",
    "batterySoc",
    "grid",
    "homePower",
    "pvEnergy",
    "pvPower",
    "siteTitle",
];

/// What evcc has said so far.
#[derive(Debug, Clone, Default)]
pub struct State {
    site: Map<String, Value>,
    /// By their place, from 0.
    loadpoints: BTreeMap<usize, Map<String, Value>>,
}

impl State {
    /// The whole state, from the answer to `/api/state`.
    pub fn read(text: &[u8]) -> Option<Self> {
        let answer: Value = serde_json::from_slice(text).ok()?;
        let whole = answer.get("result").unwrap_or(&answer).as_object()?;
        whole.contains_key("loadpoints").then(|| {
            let mut state = Self::default();
            state.lay_over(whole);
            state
        })
    }

    /// A message of the WebSocket. Returns whether something the home looks at
    /// is in it.
    pub fn hear(&mut self, text: &str) -> bool {
        match serde_json::from_str(text) {
            Ok(Value::Object(message)) => self.lay_over(&message),
            _ => false,
        }
    }

    fn lay_over(&mut self, message: &Map<String, Value>) -> bool {
        let mut is_wanted = false;
        for (path, value) in message {
            let mut steps = path.splitn(3, '.');
            let (Some(first), second, third) = (steps.next(), steps.next(), steps.next()) else {
                continue;
            };
            is_wanted |= match (first, second, third) {
                ("loadpoints", None, None) => self.lay_over_all(value),
                ("loadpoints", Some(place), Some(key)) => {
                    let place = place.parse().ok().filter(|place| *place < MOST_LOADPOINTS);
                    place.is_some_and(|place| {
                        put(self.loadpoints.entry(place).or_default(), key, value);
                        true
                    })
                }
                (key, None, None) if WANTED.contains(&key) || key == "version" => {
                    put(&mut self.site, key, value);
                    true
                }
                (key, Some(inner), None) if WANTED.contains(&key) => {
                    let outer = self.site.entry(key).or_insert_with(|| Map::new().into());
                    if let Some(outer) = outer.as_object_mut() {
                        put(outer, inner, value);
                    }
                    true
                }
                _ => false,
            };
        }
        is_wanted
    }

    /// A list of charge points takes the place of the one there was.
    fn lay_over_all(&mut self, list: &Value) -> bool {
        let Some(list) = list.as_array() else {
            return false;
        };
        let points = list.iter().take(MOST_LOADPOINTS).enumerate();
        self.loadpoints = points
            .filter_map(|(place, point)| Some((place, point.as_object()?.clone())))
            .collect();
        true
    }

    pub const fn site(&self) -> Said<'_> {
        Said(&self.site)
    }

    /// The charge points with their places, from 0.
    pub fn loadpoints(&self) -> impl Iterator<Item = (usize, Said<'_>)> {
        let points = self.loadpoints.iter();
        points.map(|(place, point)| (*place, Said(point)))
    }
}

fn put(object: &mut Map<String, Value>, key: &str, value: &Value) {
    match (object.get_mut(key), value) {
        (Some(Value::Object(before)), Value::Object(value)) => {
            before.extend(
                value
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone())),
            );
        }
        _ => {
            object.insert(key.to_owned(), value.clone());
        }
    }
}

/// One object of the state.
#[derive(Debug, Clone, Copy)]
pub struct Said<'a>(&'a Map<String, Value>);

impl<'a> Said<'a> {
    pub fn has(self, key: &str) -> bool {
        self.0.get(key).is_some_and(|value| !value.is_null())
    }

    pub fn number(self, key: &str) -> Option<f64> {
        self.0.get(key)?.as_f64()
    }

    /// A counter. One that says 0 has not been read yet: taken for a counter
    /// that begins again, it would count everything once more.
    pub fn counter(self, key: &str) -> Option<f64> {
        self.number(key).filter(|value| *value > 0.0)
    }

    pub fn text(self, key: &str) -> Option<&'a str> {
        self.0.get(key)?.as_str()
    }

    pub fn is(self, key: &str) -> bool {
        self.0.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    /// The object `key` in this one.
    pub fn inner(self, key: &str) -> Option<Self> {
        self.0.get(key)?.as_object().map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::State;

    #[test]
    fn only_what_the_home_looks_at_is_kept() {
        let mut state = State::default();
        for (message, is_wanted) in [
            (r#"{"pvPower": 5}"#, true),
            (r#"{"version": "0.310"}"#, true),
            (r#"{"grid.power": 7}"#, true),
            (r#"{"loadpoints.1.mode": "now"}"#, true),
            (r#"{"loadpoints": []}"#, true),
            (r#"{"tariffGrid": 0.3}"#, false),
            (r#"{"forecast.solar": {}}"#, false),
            (r#"{"grid.power.phase": 7}"#, false),
            (r#"{"loadpoints.31.mode": "now"}"#, true),
            (r#"{"loadpoints.32.mode": "now"}"#, false),
            (r#"{"loadpoints.one.mode": "now"}"#, false),
            (r#"{"loadpoints.0": {}}"#, false),
            (r#"{"loadpoints": 5}"#, false),
            ("[]", false),
            ("{", false),
        ] {
            assert_eq!(state.hear(message), is_wanted, "{message}");
        }
        let site = state.site();
        assert_eq!(site.number("pvPower"), Some(5.0));
        assert!(!site.has("tariffGrid"));
        assert!(site.inner("forecast").is_none());
        let grid = site.inner("grid");
        assert_eq!(grid.and_then(|grid| grid.number("power")), Some(7.0));
        let places: Vec<usize> = state.loadpoints().map(|(place, _)| place).collect();
        assert_eq!(places, [31]);
    }

    #[test]
    fn an_object_is_laid_over_and_a_value_takes_the_place() {
        let mut state = State::default();
        state.hear(r#"{"battery": {"power": 1, "soc": 50}, "pvEnergy": 0}"#);
        state.hear(r#"{"battery": {"power": 2}}"#);
        let battery = |state: &State, key| state.site().inner("battery")?.number(key);
        assert_eq!(battery(&state, "power"), Some(2.0));
        assert_eq!(battery(&state, "soc"), Some(50.0));
        // No counter has counted nothing.
        assert_eq!(state.site().counter("pvEnergy"), None);
        assert_eq!(state.site().number("pvEnergy"), Some(0.0));
        state.hear(r#"{"battery": null}"#);
        assert!(!state.site().has("battery"));
        state.hear(r#"{"battery.soc": 40}"#);
        assert_eq!(battery(&state, "soc"), None);
        // A whole state is one with charge points in it.
        assert!(State::read(br#"{"pvPower": 5}"#).is_none());
        let state = State::read(br#"{"result": {"pvPower": 5, "loadpoints": [1, {}]}}"#);
        let places = state.map(|state| state.loadpoints().map(|(place, _)| place).collect());
        assert_eq!(places, Some(vec![1]));
    }
}
