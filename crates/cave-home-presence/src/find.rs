// SPDX-License-Identifier: Apache-2.0
//! The zones of the home, who is in them, and in which one a position is
//! (`components/zone/`).

use crate::seen::Position;
use crate::view::{HOME, IN_ZONES, LATITUDE, LONGITUDE, NOT_HOME, UNAVAILABLE, UNKNOWN, View};
use cave_home_automation::place::{Circle, distance};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::BTreeSet;

/// A person or a device as the zones see them.
pub struct Somebody {
    pub entity_id: String,
    pub state: String,
    /// The ids of the zones that they are in.
    pub in_zones: Vec<String>,
    pub is_followed: bool,
}

impl Somebody {
    /// Whether the home knows where they are.
    fn is_known(&self) -> bool {
        ![UNKNOWN, UNAVAILABLE].contains(&self.state.as_str())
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
    /// The ids of those of `all` that are there, in their order.
    fn those_there(&self, all: &[Somebody]) -> Vec<String> {
        let is_there = |one: &&Somebody| one.is_known() && one.in_zones.contains(&self.entity_id);
        let mut there: Vec<String> = all
            .iter()
            .filter(is_there)
            .map(|one| one.entity_id.clone())
            .collect();
        there.sort_unstable();
        there
    }

    /// The zone with those of `people` and of `devices` in it that are there. Whoever
    /// is in several zones counts in each of them.
    ///
    /// Its state is how many they are. Home Assistant says 0 as well while it
    /// does not know where anybody is, and a rule for an empty house believes
    /// it. Here 0 means that nobody is there: it takes somebody whose place is
    /// known, and nobody who is followed and was not seen yet. Whoever is not
    /// followed is never known, and does not keep the others from leaving.
    pub fn view(&self, people: &[Somebody], devices: &[Somebody]) -> View {
        let there = self.those_there(people);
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
            .with("device_trackers", self.those_there(devices))
            .with("persons_unknown", unknown)
            .with("editable", false)
    }
}

/// The smaller one of two zones first, and of two of the same size the nearer
/// one.
fn in_order((a, first): &(f64, &KnownZone), (b, second): &(f64, &KnownZone)) -> Ordering {
    let by_size = first.radius.total_cmp(&second.radius);
    let by_id = || first.entity_id.cmp(&second.entity_id);
    by_size.then_with(|| a.total_cmp(b)).then_with(by_id)
}

/// Where a position is: the state of somebody who is there, and the ids of all
/// zones around it, the smallest first. That one says where somebody is: at the
/// desk, and not in the town.
pub fn locate(zones: &[KnownZone], position: &Position) -> (String, Vec<String>) {
    let mut around: Vec<(f64, &KnownZone)> = zones
        .iter()
        .filter_map(|zone| {
            let circle = zone.circle?;
            let distance = circle.distance_inside(position.point, position.accuracy)?;
            Some((distance, zone))
        })
        .collect();
    around.sort_by(in_order);
    let smallest = around.iter().find(|(_, zone)| !zone.is_passive);
    let state = match smallest {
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

/// The ids of the zones that somebody is in who is at home without a position: that
/// of the home, and those that have all of it in them, the smallest first
/// (`async_get_enclosing_zones`).
pub fn at_home(zones: &[KnownZone]) -> Vec<String> {
    let Some(home) = zones.iter().find(|zone| zone.is_home) else {
        return Vec::new();
    };
    let mut around: Vec<(f64, &KnownZone)> = zones
        .iter()
        .filter(|zone| !zone.is_home)
        .filter_map(|zone| {
            let (inner, outer) = (home.circle?, zone.circle?);
            let far = distance(
                (inner.latitude, inner.longitude),
                (outer.latitude, outer.longitude),
            )?;
            (far + inner.radius <= outer.radius).then_some((far, zone))
        })
        .collect();
    around.sort_by(in_order);
    let around = around.into_iter().map(|(_, zone)| zone);
    let all = std::iter::once(home).chain(around);
    all.map(|zone| zone.entity_id.clone()).collect()
}

/// The ids of the zones that somebody is in of whom no more than the state is known:
/// those of the home, if they are at home.
pub fn by_state(zones: &[KnownZone], state: &str) -> Vec<String> {
    if state == HOME {
        at_home(zones)
    } else {
        Vec::new()
    }
}

/// The ids of those of `zones` that somebody has come into (`true`) and gone out of
/// who was in the zones `from` and is in the zones `to`.
pub fn passed(
    zones: &[KnownZone],
    from: &BTreeSet<String>,
    to: &BTreeSet<String>,
) -> Vec<(String, bool)> {
    let changes = zones.iter().filter_map(|zone| {
        let is_there = to.contains(&zone.entity_id);
        let was_there = from.contains(&zone.entity_id);
        (was_there != is_there).then(|| (zone.entity_id.clone(), is_there))
    });
    changes.collect()
}

/// The zones that `entity_id` with the state `state` of an event is in: those it
/// names, or those around its position (`components/zone/trigger.py`). `None` if it
/// says nothing about where it is. Something that is not in the home is in none.
pub fn zones_of(zones: &[KnownZone], entity_id: &str, state: &Value) -> Option<BTreeSet<String>> {
    if state.is_null() {
        return Some(BTreeSet::new());
    }
    let attributes = state.get("attributes")?;
    let value = state.get("state").and_then(Value::as_str)?;
    let is_known = ![UNKNOWN, UNAVAILABLE].contains(&value);
    let named = attributes.get(IN_ZONES).and_then(Value::as_array);
    if let Some(named) = named.filter(|_| is_known) {
        let named = named.iter().filter_map(Value::as_str);
        return Some(named.map(str::to_owned).collect());
    }
    let number = |name: &str| attributes.get(name).and_then(Value::as_f64);
    let Some(point) = number(LATITUDE).zip(number(LONGITUDE)) else {
        // Some adapters say no more than whether a device is at home.
        let is_a_device = entity_id.starts_with("device_tracker.");
        let says_it = is_a_device && [HOME, NOT_HOME].contains(&value);
        return says_it.then(|| by_state(zones, value).into_iter().collect());
    };
    let accuracy = number(crate::view::GPS_ACCURACY).unwrap_or(0.0);
    let is_around = |zone: &&KnownZone| {
        let inside = |circle: Circle| circle.distance_inside(point, accuracy);
        is_known && zone.circle.and_then(inside).is_some()
    };
    let around = zones.iter().filter(is_around);
    Some(around.map(|zone| zone.entity_id.clone()).collect())
}
