// SPDX-License-Identifier: Apache-2.0
//! The zones of the home, who is in them, and in which one a position is
//! (`components/zone/__init__.py`, release 2026.5.2).

use crate::seen::{Heard, Position};
use crate::view::{HOME, LATITUDE, LONGITUDE, NOT_HOME, UNAVAILABLE, UNKNOWN, View};
use cave_home_automation::place::Circle;
use serde_json::Value;

/// A person as the zones see them.
pub struct Somebody<'a> {
    pub entity_id: &'a str,
    pub state: &'a str,
    pub is_followed: bool,
}

impl Somebody<'_> {
    /// Whether the home knows where they are.
    fn is_known(&self) -> bool {
        ![UNKNOWN, UNAVAILABLE].contains(&self.state)
    }
}

/// A zone that is in the home.
pub struct KnownZone {
    pub entity_id: String,
    /// What somebody who is there is said to be in: its name, however a person
    /// has renamed it since.
    pub name: String,
    pub is_home: bool,
    pub is_passive: bool,
    pub radius: f64,
    /// `None` for the one around a home that does not know where it is.
    pub circle: Option<Circle>,
}

impl KnownZone {
    /// Whether somebody with this state is there.
    fn has(&self, state: &str) -> bool {
        ![NOT_HOME, UNKNOWN, UNAVAILABLE].contains(&state)
            && (state.to_lowercase() == self.name.to_lowercase() || (self.is_home && state == HOME))
    }

    /// The zone with those of `people` in it that are there.
    ///
    /// Its state is how many they are. Home Assistant says 0 as well while it
    /// does not know where anybody is, and a rule for an empty house believes
    /// it. Here 0 means that nobody is there: it takes somebody whose place is
    /// known, and nobody who is followed and was not seen yet. Whoever is not
    /// followed is never known, and does not keep the others from leaving.
    pub fn view(&self, people: &[Somebody<'_>]) -> View {
        let mut there: Vec<&str> = people
            .iter()
            .filter(|one| self.has(one.state))
            .map(|one| one.entity_id)
            .collect();
        there.sort_unstable();
        let unknown = people.iter().filter(|one| !one.is_known());
        let may_be_there = unknown.clone().any(|one| one.is_followed);
        let unknown = unknown.count();
        let is_nobody_known = unknown == people.len();
        let view = if there.is_empty() && (may_be_there || is_nobody_known) {
            View::new(UNKNOWN)
        } else {
            View::new(&there.len().to_string())
        };
        view.with_some(LATITUDE, self.circle.map(|circle| circle.latitude))
            .with_some(LONGITUDE, self.circle.map(|circle| circle.longitude))
            .with("radius", self.radius)
            .with("passive", self.is_passive)
            .with("persons", there)
            .with("persons_unknown", unknown)
            .with("editable", false)
    }
}

/// Where a position is: the state of somebody who is there, and the ids of all
/// zones around it, the nearest first and of two at the same distance the
/// smaller one.
pub fn locate(zones: &[KnownZone], position: &Position) -> (String, Vec<String>) {
    let mut around: Vec<(f64, &KnownZone)> = zones
        .iter()
        .filter_map(|zone| {
            let circle = zone.circle?;
            let distance = circle.distance_inside(position.point, position.accuracy)?;
            Some((distance, zone))
        })
        .collect();
    around.sort_by(|(a, first), (b, second)| {
        let by_size = || first.radius.total_cmp(&second.radius);
        let by_id = || first.entity_id.cmp(&second.entity_id);
        a.total_cmp(b).then_with(by_size).then_with(by_id)
    });
    let nearest = around.iter().find(|(_, zone)| !zone.is_passive);
    let state = match nearest {
        Some((_, zone)) if zone.is_home => HOME,
        Some((_, zone)) => zone.name.as_str(),
        // Somebody who is in no zone is not at home, if it is known where that
        // is.
        None if zones
            .iter()
            .any(|zone| zone.is_home && zone.circle.is_some()) =>
        {
            NOT_HOME
        }
        None => UNKNOWN,
    };
    let ids = around.iter().map(|(_, zone)| zone.entity_id.clone());
    (state.to_owned(), ids.collect())
}

/// The ids of the zones that something with this state has come into and gone
/// out of (`components/zone/trigger.py`, release 2026.5.2).
///
/// Only a change from one position to another says that. Something that has
/// just been added comes from outside.
pub fn passed<'z>(zones: &'z [KnownZone], old: &Value, new: &Value) -> Vec<(&'z str, bool)> {
    let (Ok(from), Ok(to)) = (position_of(old), position_of(new)) else {
        return Vec::new();
    };
    let is_in = |circle: &Circle, position: &Option<Position>| {
        position.as_ref().is_some_and(|position| {
            let inside = circle.distance_inside(position.point, position.accuracy);
            inside.is_some()
        })
    };
    let changes = zones.iter().filter_map(|zone| {
        let circle = zone.circle.as_ref()?;
        let is_there = is_in(circle, &to);
        (is_in(circle, &from) != is_there).then_some((zone.entity_id.as_str(), is_there))
    });
    changes.collect()
}

/// A state without a position says nothing about where something is.
struct Nowhere;

/// The position in a state of an event; `None` if there was no state, or one
/// that is not known.
fn position_of(state: &Value) -> Result<Option<Position>, Nowhere> {
    if state.is_null() {
        return Ok(None);
    }
    let attribute = |name: &str| state.get("attributes")?.get(name)?.as_f64();
    let point = attribute(LATITUDE)
        .zip(attribute(LONGITUDE))
        .ok_or(Nowhere)?;
    let value = state.get("state").and_then(Value::as_str);
    let is_known = value.is_some_and(|value| ![UNKNOWN, UNAVAILABLE].contains(&value));
    Ok(is_known.then(|| Position {
        // Nobody compares it with another one.
        heard: Heard::ZERO,
        point,
        accuracy: attribute(crate::view::GPS_ACCURACY).unwrap_or(0.0),
    }))
}
