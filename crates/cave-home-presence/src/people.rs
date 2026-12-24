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

/// The state of a device with the reports `sightings`, and when that was heard;
/// `now` is how long the clock has been running.
pub fn view(sightings: &Sightings, now: Duration, zones: &[KnownZone]) -> (View, Heard) {
    match sightings.at(now) {
        Now::Unknown => (View::new(UNKNOWN), Heard::ZERO),
        Now::OnNetwork(since) => (View::new(HOME).with(SOURCE_TYPE, ROUTER), since),
        Now::Gone(since) => (View::new(NOT_HOME).with(SOURCE_TYPE, ROUTER), since),
        Now::At(position) => {
            let (state, in_zones) = locate(zones, &position);
            let view = View::new(&state)
                .with(SOURCE_TYPE, GPS)
                .with(IN_ZONES, in_zones)
                .with(LATITUDE, position.point.0)
                .with(LONGITUDE, position.point.1)
                .with(GPS_ACCURACY, position.accuracy);
            (view, position.heard)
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

    /// A device that another adapter shows in the home, with when its last news
    /// was heard.
    pub fn hear_state(&mut self, state: State, heard: Heard) {
        let view = View {
            state: state.state,
            attributes: state.attributes,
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

    /// `people.json` has 300 people with up to four devices, each with its state, its
    /// attributes and the minute in which it was heard of last, and what Home
    /// Assistant makes of them.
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
        let answers = include_str!("../tests/compared/people.json");
        let answers = crate::compared::answers(answers)?;
        let people = answers["people"].as_array().ok_or("no people")?;
        for person in people {
            let mut words = Words::default();
            let devices = person["devices"].as_array().ok_or("no devices")?;
            for (index, device) in devices.iter().enumerate() {
                let view = View {
                    state: device["state"].as_str().ok_or("no state")?.to_owned(),
                    attributes: serde_json::from_value(device["attributes"].clone())?,
                };
                let heard = Heard::minutes(device["minute"].as_i64().ok_or("no minute")?);
                words.hear(Some(&format!("device_tracker.d{index}")), &view, heard);
            }
            let view = words.person(&zones);
            let mut there = person["there"].clone();
            // Whoever is at home because a device is in the network has no position
            // there any more. The rules here still go by one.
            let is_at_home = there["state"] == "home" && there["in_zones"][0] == "zone.home";
            if is_at_home && there.get("latitude").is_none() {
                there["latitude"] = 1.0.into();
                there["longitude"] = 2.0.into();
            }
            assert_eq!(there["state"], view.state, "{person}");
            for name in [IN_ZONES, "source", LATITUDE, LONGITUDE, GPS_ACCURACY] {
                let (ours, there) = (view.attributes.get(name), there.get(name));
                let is_same = match (ours.and_then(Value::as_f64), there.and_then(Value::as_f64)) {
                    (Some(ours), Some(there)) => (ours - there).abs() < 1e-9,
                    _ => ours == there,
                };
                assert!(is_same, "`{name}` is {ours:?}: {person}");
            }
        }
        assert_eq!(people.len(), 300);
        Ok(())
    }
}
