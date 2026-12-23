// SPDX-License-Identifier: Apache-2.0
//! Phones, and the people who carry them: which of several devices says where
//! a person is (`components/person/__init__.py`, release 2026.5.2).

use crate::find::{KnownZone, locate};
use crate::seen::{Heard, Now, Sightings};
use crate::view::{
    GPS, GPS_ACCURACY, HOME, IN_ZONES, LATITUDE, LONGITUDE, NOT_HOME, ROUTER, SOURCE_TYPE,
    UNAVAILABLE, UNKNOWN, View,
};
use cave_home_hub::State;
use serde_json::Value;
use std::time::Duration;

/// What one device says about where its owner is.
struct Word {
    /// Its id, if it is something in the home.
    device: Option<String>,
    state: String,
    is_position: bool,
    point: Option<(f64, f64)>,
    accuracy: Option<f64>,
    in_zones: Vec<String>,
    heard: Heard,
}

/// The reports about a phone or about a person themselves.
pub struct Reports {
    pub sightings: Sightings,
    /// When a position was reported last, or something has changed.
    pub heard: Heard,
}

impl Reports {
    /// The state of a device with these reports.
    pub fn view(&self, now: Duration, zones: &[KnownZone]) -> View {
        match self.sightings.at(now) {
            Now::Unknown => View::new(UNKNOWN),
            Now::OnNetwork => View::new(HOME).with(SOURCE_TYPE, ROUTER),
            Now::Gone => View::new(NOT_HOME).with(SOURCE_TYPE, ROUTER),
            Now::At(position) => {
                let (state, in_zones) = locate(zones, &position);
                View::new(&state)
                    .with(SOURCE_TYPE, GPS)
                    .with(IN_ZONES, in_zones)
                    .with(LATITUDE, position.point.0)
                    .with(LONGITUDE, position.point.1)
                    .with(GPS_ACCURACY, position.accuracy)
            }
        }
    }
}

impl Word {
    fn new(device: Option<String>, view: &View, heard: Heard) -> Option<Self> {
        if [UNKNOWN, UNAVAILABLE].contains(&view.state.as_str()) {
            return None;
        }
        let number = |name: &str| view.attributes.get(name).and_then(Value::as_f64);
        let in_zones = view.attributes.get(IN_ZONES).and_then(Value::as_array);
        let in_zones = in_zones.into_iter().flatten().filter_map(Value::as_str);
        let source = view.attributes.get(SOURCE_TYPE).and_then(Value::as_str);
        Some(Self {
            device,
            state: view.state.clone(),
            is_position: source == Some(GPS),
            point: number(LATITUDE).zip(number(LONGITUDE)),
            accuracy: number(GPS_ACCURACY),
            in_zones: in_zones.map(str::to_owned).collect(),
            heard,
        })
    }
}

/// What the devices of a person say, in the order in which the person has
/// them.
#[derive(Default)]
pub struct Words(Vec<Word>);

impl Words {
    /// A device that is reported here, or with `None` the person themselves.
    pub fn hear(&mut self, device: Option<&str>, view: &View, heard: Heard) {
        self.0
            .extend(Word::new(device.map(str::to_owned), view, heard));
    }

    /// A device that another adapter shows in the home.
    pub fn hear_state(&mut self, state: State) {
        let view = View {
            state: state.state,
            attributes: state.attributes,
        };
        // Of a position that is reported again the time of the report counts,
        // of anything else that of the change. That is what the two are in Home
        // Assistant, where every position is a change.
        let is_position = view.attributes.get(SOURCE_TYPE).and_then(Value::as_str) == Some(GPS);
        let heard = if is_position {
            state.last_reported
        } else {
            state.last_updated
        };
        self.hear(Some(&state.entity_id), &view, heard);
    }

    /// The person: at home if one of the devices is in the network, else where
    /// the latest position is, else away if a device is away.
    pub fn person(&self, zones: &[KnownZone]) -> View {
        let latest = |belongs: &dyn Fn(&&Word) -> bool| {
            let mut words = self.0.iter().filter(belongs);
            let first = words.next()?;
            // Of two at the same moment the first one counts.
            Some(words.fold(
                first,
                |last, word| {
                    if word.heard > last.heard { word } else { last }
                },
            ))
        };
        let in_the_network = latest(&|word| !word.is_position && word.state == HOME);
        let word = in_the_network
            .or_else(|| latest(&|word| word.is_position))
            .or_else(|| latest(&|word| !word.is_position));
        let Some(word) = word else {
            return View::new(UNKNOWN).with(IN_ZONES, Vec::<String>::new());
        };
        // The network of the home is where the home is.
        let home = zones.iter().find(|zone| zone.is_home);
        let home = home.and_then(|zone| zone.circle);
        let point = match (word.point, in_the_network) {
            (None, Some(_)) => home.map(|circle| (circle.latitude, circle.longitude)),
            (point, _) => point,
        };
        View::new(&word.state)
            .with(IN_ZONES, word.in_zones.clone())
            .with_some(LATITUDE, point.map(|point| point.0))
            .with_some(LONGITUDE, point.map(|point| point.1))
            .with_some(GPS_ACCURACY, word.accuracy)
            .with_some("source", word.device.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cave_home_automation::place::Circle;
    use time::macros::datetime;

    /// `people.txt` has 250 people with up to four devices. Each device is its
    /// state, its source, whether it knows where it is, and when it was heard of
    /// last; behind the `=` stand the state, the source, the latitude and the
    /// accuracy that Home Assistant 2026.5.2 gives the person.
    #[test]
    fn a_person_is_where_home_assistant_says() -> Result<(), Box<dyn std::error::Error>> {
        let home = KnownZone {
            entity_id: "zone.home".to_owned(),
            name: "Home".to_owned(),
            is_home: true,
            is_passive: false,
            radius: 100.0,
            circle: Some(Circle {
                latitude: 1.0,
                longitude: 2.0,
                radius: 100.0,
            }),
        };
        let zones = [home];
        let mut people = 0;
        for line in include_str!("../tests/people.txt").lines() {
            let (devices, expected) = line.split_once(" = ").ok_or(line)?;
            let mut words = Words::default();
            for (index, device) in (0_i32..).zip(devices.split(' ')) {
                let parts: Vec<&str> = device.split(',').collect();
                let [state, source, place, heard] = parts.as_slice() else {
                    return Err(line.into());
                };
                let mut view = View::new(state).with(SOURCE_TYPE, *source);
                if *place == "at" {
                    let number = f64::from(index);
                    view = view
                        .with(LATITUDE, 10.0 + number)
                        .with(LONGITUDE, 20.0 + number)
                        .with(GPS_ACCURACY, number);
                }
                let heard =
                    datetime!(2021-06-01 0:00 UTC) + time::Duration::minutes(heard.parse()?);
                words.hear(Some(&format!("device_tracker.d{index}")), &view, heard);
            }
            let view = words.person(&zones);
            let shown = |name: &str| match view.attributes.get(name) {
                Some(Value::String(text)) => text.clone(),
                Some(value) => value.to_string(),
                None => "-".to_owned(),
            };
            let accuracy = shown(GPS_ACCURACY).replace(".0", "");
            let found = [
                view.state.clone(),
                shown("source"),
                shown(LATITUDE),
                accuracy,
            ];
            assert_eq!(found.join(" "), expected, "{line}");
            people += 1;
        }
        assert_eq!(people, 250);
        Ok(())
    }
}
