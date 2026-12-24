// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Port of `homeassistant.helpers.area_registry`.
//!
//! The area registry is a flat `id -> AreaEntry` store. Areas are created by
//! name; the id is the slug of that name (de-duplicated with `_2`/`_3`
//! suffixes), and a second create with a name that normalises to an existing
//! area's name is rejected. Areas can carry aliases, an optional floor, an
//! icon and a picture.

use crate::util::{ensure_unique_string, slugify};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AreaError {
    #[error("area name {0:?} is already in use")]
    DuplicateName(String),
    #[error("no area with id {0:?}")]
    UnknownId(String),
    #[error("area name must not be empty")]
    EmptyName,
}

/// Port of `homeassistant.helpers.area_registry.AreaEntry`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AreaEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub aliases: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

/// What the names of one area have in common: the size of the letters and the
/// spaces make no other name of it, and everything else does. `"Büro"` and
/// `"BÜRO"` are one name, `"Büro"` and `"Buro"` are two, and so are `"1. Kat"`
/// and `"-1. Kat"`, whose ids differ only in a number.
///
/// Port of `homeassistant.helpers.normalized_name_base_registry.normalize_name`,
/// which is `name.casefold().replace(" ", "")`. A letter that is made small, large
/// and small again is what `casefold` makes of it (`tools/compare.py`),
/// `ß` is `ss` for instance, but for the `ı` of Turkish: it is small, and its
/// large letter is also that of `i`.
#[must_use]
pub(crate) fn normalize_name(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    for c in name.chars().filter(|c| *c != ' ') {
        if c == 'ı' {
            normalized.push(c);
        } else {
            let large = c.to_lowercase().flat_map(char::to_uppercase);
            normalized.extend(large.flat_map(char::to_lowercase));
        }
    }
    normalized
}

#[derive(Default)]
struct AreaInner {
    areas: BTreeMap<String, AreaEntry>,
}

/// Port of `homeassistant.helpers.area_registry.AreaRegistry`.
#[derive(Clone, Default)]
pub struct AreaRegistry {
    inner: Arc<RwLock<AreaInner>>,
}

impl AreaRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `async_create` — create an area from a name, generating a unique
    /// slug id. Rejects an empty name or a name colliding (after
    /// normalisation) with an existing area.
    ///
    /// # Errors
    /// [`AreaError::EmptyName`] if `name` slugs to nothing;
    /// [`AreaError::DuplicateName`] if it normalises to an existing area.
    pub fn create(&self, name: impl Into<String>) -> Result<AreaEntry, AreaError> {
        let name = name.into();
        let slug = slugify(&name);
        if slug.is_empty() {
            return Err(AreaError::EmptyName);
        }
        let normalized = normalize_name(&name);
        let mut guard = self.inner.write();
        if guard
            .areas
            .values()
            .any(|a| normalize_name(&a.name) == normalized)
        {
            return Err(AreaError::DuplicateName(name));
        }
        let existing: HashSet<String> = guard.areas.keys().cloned().collect();
        let id = ensure_unique_string(&slug, &existing);
        let entry = AreaEntry {
            id: id.clone(),
            name,
            ..AreaEntry::default()
        };
        guard.areas.insert(id, entry.clone());
        drop(guard);
        Ok(entry)
    }

    /// Put `entry` back under the id it has, as Home Assistant does with what
    /// it has stored (`async_load`): its name is not asked for again, neither
    /// what the id would be today nor whether another area has it.
    ///
    /// Returns whether it is there now. It is not if its id is taken or is
    /// none that this registry gives, or if its name slugs to nothing.
    #[must_use]
    pub fn restore(&self, entry: AreaEntry) -> bool {
        let is_id = !entry.id.is_empty() && slugify(&entry.id) == entry.id;
        if !is_id || slugify(&entry.name).is_empty() {
            return false;
        }
        match self.inner.write().areas.entry(entry.id.clone()) {
            Entry::Vacant(place) => {
                place.insert(entry);
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    /// `async_get_area`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<AreaEntry> {
        self.inner.read().areas.get(id).cloned()
    }

    /// `async_get_area_by_name` — match on the normalised name.
    #[must_use]
    pub fn get_by_name(&self, name: &str) -> Option<AreaEntry> {
        let normalized = normalize_name(name);
        self.inner
            .read()
            .areas
            .values()
            .find(|a| normalize_name(&a.name) == normalized)
            .cloned()
    }

    /// `async_update` — replace the mutable fields of an existing area.
    /// Renaming to a name that collides with a *different* area is rejected;
    /// writing the name it has in another way is not.
    ///
    /// # Errors
    /// [`AreaError::UnknownId`] if `id` is not registered;
    /// [`AreaError::EmptyName`] / [`AreaError::DuplicateName`] on a bad rename.
    pub fn update(&self, id: &str, changes: AreaUpdate) -> Result<AreaEntry, AreaError> {
        let mut guard = self.inner.write();
        let Some(before) = guard.areas.get(id) else {
            return Err(AreaError::UnknownId(id.to_owned()));
        };
        // A rename must not collide with a *different* area's normalised name.
        if let Some(new_name) = &changes.name {
            if slugify(new_name).is_empty() {
                return Err(AreaError::EmptyName);
            }
            let normalized = normalize_name(new_name);
            let is_new = normalize_name(&before.name) != normalized;
            let is_taken = |area: &AreaEntry| normalize_name(&area.name) == normalized;
            if is_new && guard.areas.values().any(is_taken) {
                return Err(AreaError::DuplicateName(new_name.clone()));
            }
        }
        let Some(entry) = guard.areas.get_mut(id) else {
            return Err(AreaError::UnknownId(id.to_owned()));
        };
        if let Some(name) = changes.name {
            entry.name = name;
        }
        if let Some(aliases) = changes.aliases {
            entry.aliases = aliases;
        }
        if let Some(floor_id) = changes.floor_id {
            entry.floor_id = floor_id;
        }
        if let Some(icon) = changes.icon {
            entry.icon = icon;
        }
        if let Some(picture) = changes.picture {
            entry.picture = picture;
        }
        let updated = entry.clone();
        drop(guard);
        Ok(updated)
    }

    /// `async_delete` — remove an area, returning the removed entry.
    #[must_use]
    pub fn delete(&self, id: &str) -> Option<AreaEntry> {
        self.inner.write().areas.remove(id)
    }

    /// `async_list_areas` — every area, ordered by id.
    #[must_use]
    pub fn list(&self) -> Vec<AreaEntry> {
        self.inner.read().areas.values().cloned().collect()
    }
}

/// Field-level changes for [`AreaRegistry::update`]. `None` leaves a field
/// untouched; `Some` overwrites it.
#[derive(Clone, Debug, Default)]
pub struct AreaUpdate {
    pub name: Option<String>,
    pub aliases: Option<BTreeSet<String>>,
    pub floor_id: Option<Option<String>>,
    pub icon: Option<Option<String>>,
    pub picture: Option<Option<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn create_generates_slug_id_and_dedupes() -> TestResult {
        let reg = AreaRegistry::new();
        let a = reg.create("Living Room")?;
        assert_eq!(a.id, "living_room");
        assert_eq!(a.name, "Living Room");
        // the same name, in other letters and with other spaces
        let b = reg.create("LIVINGroom ").map(|e| e.id);
        assert_eq!(b, Err(AreaError::DuplicateName("LIVINGroom ".into())));
        // different names that slug to the same id get a _2 suffix
        assert_eq!(reg.create("Living Room!")?.id, "living_room_2");
        assert_eq!(reg.create("Living Room 2")?.id, "living_room_2_2");
        Ok(())
    }

    /// The first floor and the one below the ground.
    #[test]
    fn names_that_differ_in_a_sign_are_two_areas() -> TestResult {
        let reg = AreaRegistry::new();
        for (name, id) in [
            ("1. Kat", "1_kat"),
            ("-1. Kat", "1_kat_2"),
            ("Etage 1", "etage_1"),
            ("Etage -1", "etage_1_2"),
        ] {
            assert_eq!(reg.create(name)?.id, id);
        }
        for (name, id) in [("1. kat", "1_kat"), ("-1.Kat", "1_kat_2")] {
            assert_eq!(reg.get_by_name(name).map(|area| area.id), Some(id.into()));
        }
        let rename = AreaUpdate {
            name: Some("-1. Kat".into()),
            ..AreaUpdate::default()
        };
        assert_eq!(
            reg.update("1_kat", rename),
            Err(AreaError::DuplicateName("-1. Kat".into()))
        );
        Ok(())
    }

    /// `name.casefold().replace(" ", "")`, asked in Python 3.13 on 2026-12-23.
    #[test]
    fn large_and_small_letters_and_spaces_make_no_other_name() -> TestResult {
        for (name, same) in [
            ("Büro", "BÜRO"),
            ("Großes Bad", "GROSSES BAD"),
            ("Großes Bad", "großesbad"),
            ("Διάδρομος", "ΔΙΆΔΡΟΜΟΣ"),
            ("Кухня", "КУХНЯ"),
            ("İkinci oda", "i\u{307}kinci oda"),
        ] {
            let reg = AreaRegistry::new();
            reg.create(name)?;
            let again = reg.create(same).map(|area| area.id);
            assert_eq!(again, Err(AreaError::DuplicateName(same.into())), "{name}");
        }
        for (name, other) in [
            ("Büro", "Buro"),
            ("Çocuk odası", "Çocuk odasi"),
            ("Çocuk odası", "ÇOCUK ODASI"),
            ("Bad/WC", "Bad WC"),
            ("Bad\u{a0}2", "Bad 2"),
        ] {
            let reg = AreaRegistry::new();
            let first = reg.create(name)?;
            let second = reg
                .create(other)
                .map_err(|error| format!("{other}: {error}"))?;
            assert_eq!(second.id, format!("{}_2", first.id));
        }
        Ok(())
    }

    fn entry(id: &str, name: &str) -> AreaEntry {
        AreaEntry {
            id: id.to_owned(),
            name: name.to_owned(),
            ..AreaEntry::default()
        }
    }

    #[test]
    fn an_area_is_put_back_under_its_id() -> TestResult {
        let reg = AreaRegistry::new();
        // It was called something else when it was made.
        let kitchen = AreaEntry {
            floor_id: Some("ground".into()),
            ..entry("kitchen", "Pantry")
        };
        assert!(reg.restore(kitchen.clone()));
        assert_eq!(reg.get("kitchen"), Some(kitchen.clone()));
        // The id is taken, or is none that this registry gives.
        for id in ["kitchen", "", "The hall", "_hall", "küche"] {
            assert!(!reg.restore(entry(id, "Hall")), "{id}");
        }
        // The name is none.
        for name in ["", " ", "-!"] {
            assert!(!reg.restore(entry("hall", name)), "{name}");
        }
        assert_eq!(reg.list(), [kitchen]);
        // A new one knows of it.
        assert_eq!(reg.create("Kitchen")?.id, "kitchen_2");
        Ok(())
    }

    /// Whoever has written the entries down may have told names apart in
    /// another way.
    #[test]
    fn areas_with_one_name_are_put_back_as_they_are() -> TestResult {
        let reg = AreaRegistry::new();
        assert!(reg.restore(entry("kat_1", "Kat 1")));
        assert!(reg.restore(entry("kat1", "Kat1")));
        assert_eq!(reg.list().len(), 2);
        // There is no third one, and no other area takes the name.
        let taken = || Err(AreaError::DuplicateName("KAT 1".into()));
        assert_eq!(reg.create("KAT 1"), taken());
        let hall = reg.create("Hall")?;
        let called = |name: &str| AreaUpdate {
            name: Some(name.to_owned()),
            ..AreaUpdate::default()
        };
        assert_eq!(reg.update(&hall.id, called("KAT 1")), taken());
        // The two that have it can write it in another way, or give it up.
        assert_eq!(reg.update("kat1", called("KAT 1"))?.name, "KAT 1");
        assert_eq!(reg.update("kat1", called("Attic"))?.name, "Attic");
        assert_eq!(reg.update("kat1", called("KAT 1")), taken());
        Ok(())
    }

    #[test]
    fn empty_name_rejected() -> TestResult {
        let reg = AreaRegistry::new();
        assert_eq!(
            reg.create("   ").err().ok_or("expected an error")?,
            AreaError::EmptyName
        );
        Ok(())
    }

    #[test]
    fn get_and_get_by_name() -> TestResult {
        let reg = AreaRegistry::new();
        let a = reg.create("Kitchen")?;
        assert_eq!(reg.get(&a.id), Some(a.clone()));
        // name lookup is normalised (case / whitespace insensitive)
        assert_eq!(
            reg.get_by_name("  kitchen ").map(|e| e.id),
            Some("kitchen".into())
        );
        assert!(reg.get_by_name("nowhere").is_none());
        Ok(())
    }

    #[test]
    fn update_fields_and_rename_collision() -> TestResult {
        let reg = AreaRegistry::new();
        let kitchen = reg.create("Kitchen")?;
        let bedroom = reg.create("Bedroom")?;

        let changes = AreaUpdate {
            floor_id: Some(Some("ground".into())),
            aliases: Some(BTreeSet::from(["cookspace".to_owned()])),
            ..AreaUpdate::default()
        };
        let updated = reg.update(&kitchen.id, changes)?;
        assert_eq!(updated.floor_id.as_deref(), Some("ground"));
        assert!(updated.aliases.contains("cookspace"));
        // id never changes on update
        assert_eq!(updated.id, "kitchen");

        // renaming bedroom → "Kitchen" collides
        let rename = AreaUpdate {
            name: Some("Kitchen".into()),
            ..AreaUpdate::default()
        };
        assert_eq!(
            reg.update(&bedroom.id, rename)
                .err()
                .ok_or("expected an error")?,
            AreaError::DuplicateName("Kitchen".into())
        );
        // renaming to a fresh name works and frees the old name
        let rename_ok = AreaUpdate {
            name: Some("Main Bedroom".into()),
            ..AreaUpdate::default()
        };
        let r = reg.update(&bedroom.id, rename_ok)?;
        assert_eq!(r.name, "Main Bedroom");
        assert!(reg.get_by_name("bedroom").is_none());
        Ok(())
    }

    #[test]
    fn update_unknown_id_errors() -> TestResult {
        let reg = AreaRegistry::new();
        assert_eq!(
            reg.update("ghost", AreaUpdate::default())
                .err()
                .ok_or("expected an error")?,
            AreaError::UnknownId("ghost".into())
        );
        Ok(())
    }

    #[test]
    fn delete_removes_and_frees_name() -> TestResult {
        let reg = AreaRegistry::new();
        let a = reg.create("Garage")?;
        assert_eq!(reg.delete(&a.id), Some(a));
        assert!(reg.get("garage").is_none());
        // name is free again
        let b = reg.create("Garage")?;
        assert_eq!(b.id, "garage");
        assert!(reg.delete("garage").is_some());
        assert!(reg.delete("garage").is_none());
        Ok(())
    }

    #[test]
    fn list_is_ordered_by_id() -> TestResult {
        let reg = AreaRegistry::new();
        reg.create("Zen Den")?;
        reg.create("Attic")?;
        let ids: Vec<_> = reg.list().into_iter().map(|e| e.id).collect();
        assert_eq!(ids, vec!["attic", "zen_den"]);
        Ok(())
    }

    // silence unused-import warnings in the RED skeleton
    #[allow(dead_code)]
    fn _uses(s: &HashSet<String>) -> String {
        ensure_unique_string("x", s) + &slugify("y")
    }
}
