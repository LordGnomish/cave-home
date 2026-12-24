// SPDX-License-Identifier: Apache-2.0
//! The grandma-friendly navigation tree: Home → Areas (rooms) → Entities.
//!
//! "Rooms over hierarchies" (`docs/ui-language.md`): a resident navigates by
//! room, never by technology. An [`Area`] is a room ("Living room"); an
//! [`Entity`] is one controllable thing in it (a light, a lock, a sensor).
//!
//! This module is pure data + lookup; it holds no network or protocol state.

use crate::label::Lang;
use crate::words::{self, Words};

/// The device classes the Portal knows how to render. This is the Lovelace-class
/// "domain" set, named in plain terms. New domains are added here as the rest of
/// cave-home grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Domain {
    /// A light or lamp.
    Light,
    /// A switch / smart plug.
    Switch,
    /// A fan, on the ceiling or on a table.
    Fan,
    /// A door lock.
    Lock,
    /// A blind, curtain, garage door — anything that opens and closes.
    Cover,
    /// A thermostat / heating zone.
    Climate,
    /// A camera feed.
    Camera,
    /// A read-only measurement (temperature, humidity, power, …).
    Sensor,
    /// A binary read-only sensor (motion, door-open, …).
    BinarySensor,
    /// A saved scene ("Evening", "Movie night").
    Scene,
    /// A media player (speaker / TV).
    MediaPlayer,
}

impl Domain {
    /// All domains, for exhaustive iteration in tests and auto-generation.
    pub const ALL: [Self; 11] = [
        Self::Light,
        Self::Switch,
        Self::Fan,
        Self::Lock,
        Self::Cover,
        Self::Climate,
        Self::Camera,
        Self::Sensor,
        Self::BinarySensor,
        Self::Scene,
        Self::MediaPlayer,
    ];

    /// Whether a device of this kind has a motor, or can move one, as a scene with
    /// a lock in it. It may answer when that is there, and not when it begins to
    /// move.
    #[must_use]
    pub const fn has_a_motor(self) -> bool {
        matches!(self, Self::Lock | Self::Cover | Self::Scene)
    }

    /// Whether a domain is something the resident *controls* (vs. only reads).
    /// Used by auto-generation to decide button affordances.
    #[must_use]
    pub const fn is_controllable(self) -> bool {
        matches!(
            self,
            Self::Light
                | Self::Switch
                | Self::Fan
                | Self::Lock
                | Self::Cover
                | Self::Climate
                | Self::Scene
                | Self::MediaPlayer
        )
    }
}

/// Something that the home says about itself: it is no device and stands in no
/// room. A page has its name in the language of the reader, until a person gives
/// it another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Own {
    /// When the last copy of the home was made.
    LastBackup,
    /// What is wrong with the copies of the home.
    BackupProblem,
}

impl Own {
    pub(crate) const fn name(self) -> Words {
        match self {
            Self::LastBackup => words::LAST_BACKUP,
            Self::BackupProblem => words::BACKUP_PROBLEM,
        }
    }

    /// Whether `name` is what a page calls it, in any language.
    #[must_use]
    pub fn is_called(self, name: &str) -> bool {
        Lang::ALL.iter().any(|lang| self.name().text(*lang) == name)
    }
}

/// One controllable / observable thing in the home. `id` is an opaque stable
/// handle (never shown to the resident); `name` is the friendly name and `area`
/// the room it lives in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entity {
    /// Opaque stable identity. Developer-view only; never rendered on a tile.
    pub id: String,
    /// Friendly, resident-facing name ("Ceiling light").
    pub name: String,
    /// What kind of device this is.
    pub domain: Domain,
    /// The id of the [`Area`] this entity belongs to, if assigned.
    pub area: Option<String>,
    /// What people call that room, for a question that names it.
    pub area_name: Option<String>,
    /// What the home says with it about itself, if it is that. Its name is empty
    /// unless a person has given it one.
    pub own: Option<Own>,
}

impl Entity {
    /// Build an entity. `id` and `name` are taken verbatim; trimming/validation
    /// of friendly names is the caller's job (the device-onboarding flow).
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        domain: Domain,
        area: Option<impl Into<String>>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            domain,
            area: area.map(Into::into),
            area_name: None,
            own: None,
        }
    }
}

/// A room. `icon` is a logical icon name the (deferred) frontend maps to a glyph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Area {
    /// Opaque stable id.
    pub id: String,
    /// Friendly room name ("Living room").
    pub name: String,
    /// Logical icon name ("sofa", "bed", "kitchen", …).
    pub icon: String,
}

impl Area {
    /// Build a room.
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>, icon: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            icon: icon.into(),
        }
    }
}

/// The whole home: its rooms and its entities. This is the registry the Portal
/// reads to build a navigation tree and to auto-generate a dashboard.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Home {
    areas: Vec<Area>,
    entities: Vec<Entity>,
    unshown: Vec<Unshown>,
    own: Vec<Entity>,
}

/// A device of a kind that no page can show yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unshown {
    /// What the household calls it.
    pub name: String,
    /// The name of its room, if it is in one.
    pub room: Option<String>,
}

impl Home {
    /// An empty home.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a room. If a room with the same id already exists it is replaced
    /// (idempotent re-sync from the device registry).
    pub fn add_area(&mut self, area: Area) -> &mut Self {
        if let Some(slot) = self.areas.iter_mut().find(|a| a.id == area.id) {
            *slot = area;
        } else {
            self.areas.push(area);
        }
        self
    }

    /// Register an entity (same replace-by-id semantics as [`Home::add_area`]).
    pub fn add_entity(&mut self, entity: Entity) -> &mut Self {
        if let Some(slot) = self.entities.iter_mut().find(|e| e.id == entity.id) {
            *slot = entity;
        } else {
            self.entities.push(entity);
        }
        self
    }

    /// Note a device that there is no tile for, so that the page can say so.
    pub fn add_unshown(&mut self, device: Unshown) -> &mut Self {
        self.unshown.push(device);
        self
    }

    /// The devices that there is no tile for, in insertion order.
    #[must_use]
    pub fn unshown(&self) -> &[Unshown] {
        &self.unshown
    }

    /// Have the home say `own` about itself, after what it says already.
    pub fn say_own(&mut self, own: Entity) -> &mut Self {
        self.own.push(own);
        self
    }

    /// What the home says about itself at this moment. A home that says nothing
    /// has nothing to say.
    #[must_use]
    pub fn own(&self) -> &[Entity] {
        &self.own
    }

    /// All rooms, in insertion order.
    #[must_use]
    pub fn areas(&self) -> &[Area] {
        &self.areas
    }

    /// All entities, in insertion order.
    #[must_use]
    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    /// Look up a room by id.
    #[must_use]
    pub fn area(&self, id: &str) -> Option<&Area> {
        self.areas.iter().find(|a| a.id == id)
    }

    /// The entities assigned to a given room, in insertion order.
    #[must_use]
    pub fn entities_in(&self, area_id: &str) -> Vec<&Entity> {
        self.entities
            .iter()
            .filter(|e| e.area.as_deref() == Some(area_id))
            .collect()
    }

    /// Entities not assigned to any room, or to one that does not exist. The
    /// Portal groups these under an "Other" view so nothing is ever silently
    /// hidden.
    #[must_use]
    pub fn unassigned(&self) -> Vec<&Entity> {
        self.entities
            .iter()
            .filter(|e| e.area.as_deref().is_none_or(|id| self.area(id).is_none()))
            .collect()
    }

    /// `true` when the home has no rooms and no devices (drives the empty state).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.areas.is_empty() && self.entities.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Home {
        let mut h = Home::new();
        h.add_area(Area::new("living", "Living room", "sofa"));
        h.add_area(Area::new("bed", "Bedroom", "bed"));
        h.add_entity(Entity::new(
            "l1",
            "Ceiling light",
            Domain::Light,
            Some("living"),
        ));
        h.add_entity(Entity::new(
            "l2",
            "Floor lamp",
            Domain::Light,
            Some("living"),
        ));
        h.add_entity(Entity::new(
            "lk",
            "Front door",
            Domain::Lock,
            Some("living"),
        ));
        h.add_entity(Entity::new(
            "bl",
            "Reading light",
            Domain::Light,
            Some("bed"),
        ));
        h.add_entity(Entity::new(
            "orphan",
            "Garage plug",
            Domain::Switch,
            None::<String>,
        ));
        h
    }

    #[test]
    fn empty_home_reports_empty() {
        assert!(Home::new().is_empty());
        assert!(!sample().is_empty());
    }

    #[test]
    fn entities_group_by_area() {
        let h = sample();
        assert_eq!(h.entities_in("living").len(), 3);
        assert_eq!(h.entities_in("bed").len(), 1);
        assert_eq!(h.entities_in("nope").len(), 0);
    }

    #[test]
    fn unassigned_entities_are_surfaced() {
        let h = sample();
        let orphans = h.unassigned();
        assert_eq!(orphans.len(), 1);
        assert_eq!(orphans[0].name, "Garage plug");
    }

    #[test]
    fn a_device_whose_room_does_not_exist_has_no_room() {
        let mut h = sample();
        h.add_entity(Entity::new("fan", "Fan", Domain::Switch, Some("attic")));
        let names: Vec<_> = h.unassigned().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Garage plug", "Fan"]);
        // The room arrives later: the device is in it and no longer without.
        h.add_area(Area::new("attic", "Attic", "door"));
        assert_eq!(h.unassigned().len(), 1);
        assert_eq!(h.entities_in("attic").len(), 1);
    }

    #[test]
    fn area_lookup_works() {
        let h = sample();
        assert_eq!(h.area("bed").map(|a| a.name.as_str()), Some("Bedroom"));
        assert!(h.area("missing").is_none());
    }

    #[test]
    fn add_is_idempotent_by_id() {
        let mut h = Home::new();
        h.add_area(Area::new("living", "Living room", "sofa"));
        h.add_area(Area::new("living", "Lounge", "sofa")); // re-sync rename
        assert_eq!(h.areas().len(), 1);
        assert_eq!(h.area("living").map(|a| a.name.as_str()), Some("Lounge"));

        h.add_entity(Entity::new("x", "A", Domain::Light, Some("living")));
        h.add_entity(Entity::new("x", "B", Domain::Light, Some("living")));
        assert_eq!(h.entities().len(), 1);
        assert_eq!(h.entities()[0].name, "B");
    }

    #[test]
    fn controllable_domains_classified() {
        assert!(Domain::Light.is_controllable());
        assert!(Domain::Lock.is_controllable());
        assert!(!Domain::Sensor.is_controllable());
        assert!(!Domain::Camera.is_controllable());
        assert!(!Domain::BinarySensor.is_controllable());
    }
}
