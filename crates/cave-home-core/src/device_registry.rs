// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Port of `homeassistant.helpers.device_registry`.
//!
//! Physical devices keyed by an opaque generated id. A device is matched on
//! the *set* of its `identifiers` (integration `(domain, id)` tuples) and
//! `connections` (`(type, value)` hardware addresses): `get_or_create` finds
//! any existing device sharing at least one identifier or connection and
//! merges into it, otherwise it mints a new entry. Devices link to a parent
//! hub via `via_device_id`, to an area via `area_id`, and remember which
//! config entries reference them.

use crate::entity::DeviceInfo;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DeviceError {
    #[error("device hint has neither identifiers nor connections")]
    NoIdentity,
    #[error("no device with id {0:?}")]
    UnknownId(String),
}

/// Port of `homeassistant.helpers.device_registry.DeviceEntry`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceEntry {
    pub id: String,
    #[serde(default)]
    pub identifiers: BTreeSet<(String, String)>,
    #[serde(default)]
    pub connections: BTreeSet<(String, String)>,
    #[serde(default)]
    pub config_entries: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// User override for `name` (takes precedence in the frontend).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_by_user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sw_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hw_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_id: Option<String>,
}

impl DeviceEntry {
    /// The name shown in the UI — `name_by_user` if the user set one, else the
    /// integration-supplied `name`.
    #[must_use]
    pub fn display_name(&self) -> Option<&str> {
        self.name_by_user.as_deref().or(self.name.as_deref())
    }
}

/// Overwrite `slot` with `incoming` only when the hint actually supplies a
/// value — a `None` hint never erases data already on the device entry.
fn merge_opt(slot: &mut Option<String>, incoming: Option<&String>) {
    if let Some(value) = incoming {
        *slot = Some(value.clone());
    }
}

#[derive(Default)]
struct DeviceInner {
    devices: HashMap<String, DeviceEntry>,
}

/// Port of `homeassistant.helpers.device_registry.DeviceRegistry`.
#[derive(Clone, Default)]
pub struct DeviceRegistry {
    inner: Arc<RwLock<DeviceInner>>,
}

impl DeviceRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `async_get_or_create` — find a device sharing any identifier or
    /// connection with `info` and merge the new metadata into it, or create a
    /// new device. `config_entry_id` is recorded on the (possibly pre-existing)
    /// device. `via_device` in `info` is resolved to the parent's `id` when the
    /// parent is already registered.
    ///
    /// # Errors
    /// [`DeviceError::NoIdentity`] if `info` carries neither identifiers nor
    /// connections (HA rejects identity-less devices).
    pub fn get_or_create(
        &self,
        config_entry_id: &str,
        info: &DeviceInfo,
    ) -> Result<DeviceEntry, DeviceError> {
        let identifiers: BTreeSet<(String, String)> = info.identifiers.iter().cloned().collect();
        let connections: BTreeSet<(String, String)> = info.connections.iter().cloned().collect();
        if identifiers.is_empty() && connections.is_empty() {
            return Err(DeviceError::NoIdentity);
        }

        let mut guard = self.inner.write();

        // Resolve a `via_device` (domain, id) tuple to the parent device's id
        // by scanning current identifiers — done before the mutable borrow.
        let via_device_id = info.via_device.as_ref().and_then(|tuple| {
            guard
                .devices
                .values()
                .find(|d| d.identifiers.contains(tuple))
                .map(|d| d.id.clone())
        });

        // Find an existing device sharing any identifier or connection.
        let existing_id = guard
            .devices
            .values()
            .find(|d| {
                d.identifiers.iter().any(|i| identifiers.contains(i))
                    || d.connections.iter().any(|c| connections.contains(c))
            })
            .map(|d| d.id.clone());

        let id = existing_id.unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        let entry = guard
            .devices
            .entry(id.clone())
            .or_insert_with(|| DeviceEntry {
                id: id.clone(),
                ..DeviceEntry::default()
            });

        // Union the identity sets and record the config entry.
        entry.identifiers.extend(identifiers);
        entry.connections.extend(connections);
        entry.config_entries.insert(config_entry_id.to_owned());

        // Fill metadata fields the hint provides; preserve what is already set.
        merge_opt(&mut entry.manufacturer, info.manufacturer.as_ref());
        merge_opt(&mut entry.model, info.model.as_ref());
        merge_opt(&mut entry.name, info.name.as_ref());
        merge_opt(&mut entry.sw_version, info.sw_version.as_ref());
        merge_opt(&mut entry.hw_version, info.hw_version.as_ref());
        merge_opt(&mut entry.serial_number, info.serial_number.as_ref());
        if via_device_id.is_some() {
            entry.via_device_id = via_device_id;
        }
        if entry.area_id.is_none() {
            if let Some(area) = &info.suggested_area {
                entry.area_id = Some(area.clone());
            }
        }

        let merged = entry.clone();
        drop(guard);
        Ok(merged)
    }

    /// `async_get`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<DeviceEntry> {
        self.inner.read().devices.get(id).cloned()
    }

    /// `async_get_device` — locate by a shared identifier or connection.
    #[must_use]
    pub fn get_device(
        &self,
        identifiers: &BTreeSet<(String, String)>,
        connections: &BTreeSet<(String, String)>,
    ) -> Option<DeviceEntry> {
        self.inner
            .read()
            .devices
            .values()
            .find(|d| {
                d.identifiers.iter().any(|i| identifiers.contains(i))
                    || d.connections.iter().any(|c| connections.contains(c))
            })
            .cloned()
    }

    /// `async_update_device` — overwrite mutable fields.
    ///
    /// # Errors
    /// [`DeviceError::UnknownId`] if `id` is not registered.
    pub fn update(&self, id: &str, changes: DeviceUpdate) -> Result<DeviceEntry, DeviceError> {
        let mut guard = self.inner.write();
        let Some(entry) = guard.devices.get_mut(id) else {
            return Err(DeviceError::UnknownId(id.to_owned()));
        };
        if let Some(area_id) = changes.area_id {
            entry.area_id = area_id;
        }
        if let Some(name_by_user) = changes.name_by_user {
            entry.name_by_user = name_by_user;
        }
        if let Some(sw_version) = changes.sw_version {
            entry.sw_version = sw_version;
        }
        let updated = entry.clone();
        drop(guard);
        Ok(updated)
    }

    /// Have what `identifier` stands for leave the device `id` and be one of its
    /// own, in the same room and behind the same device. Its name comes with the
    /// next [`get_or_create`](Self::get_or_create). `None` if it is not in there,
    /// or alone.
    #[must_use]
    pub fn take_out(&self, id: &str, identifier: &(String, String)) -> Option<DeviceEntry> {
        let mut guard = self.inner.write();
        let entry = guard.devices.get_mut(id)?;
        if entry.identifiers.len() < 2 || !entry.identifiers.remove(identifier) {
            return None;
        }
        let new = DeviceEntry {
            id: Uuid::new_v4().simple().to_string(),
            identifiers: BTreeSet::from([identifier.clone()]),
            config_entries: entry.config_entries.clone(),
            via_device_id: entry.via_device_id.clone(),
            area_id: entry.area_id.clone(),
            ..DeviceEntry::default()
        };
        guard.devices.insert(new.id.clone(), new.clone());
        drop(guard);
        Some(new)
    }

    /// `async_remove_device`.
    #[must_use]
    pub fn remove(&self, id: &str) -> Option<DeviceEntry> {
        self.inner.write().devices.remove(id)
    }

    /// Every device assigned to `area_id`.
    #[must_use]
    pub fn devices_for_area(&self, area_id: &str) -> Vec<DeviceEntry> {
        self.inner
            .read()
            .devices
            .values()
            .filter(|d| d.area_id.as_deref() == Some(area_id))
            .cloned()
            .collect()
    }

    /// Every device, ordered by id.
    #[must_use]
    pub fn list(&self) -> Vec<DeviceEntry> {
        let mut v: Vec<_> = self.inner.read().devices.values().cloned().collect();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }
}

/// Field-level changes for [`DeviceRegistry::update`].
#[derive(Clone, Debug, Default)]
pub struct DeviceUpdate {
    pub area_id: Option<Option<String>>,
    pub name_by_user: Option<Option<String>>,
    pub sw_version: Option<Option<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn info(ids: &[(&str, &str)]) -> DeviceInfo {
        DeviceInfo {
            identifiers: ids
                .iter()
                .map(|(d, i)| ((*d).to_owned(), (*i).to_owned()))
                .collect(),
            ..DeviceInfo::default()
        }
    }

    #[test]
    fn get_or_create_creates_then_merges_on_shared_identifier() -> TestResult {
        let reg = DeviceRegistry::new();
        let mut first = info(&[("hue", "0017")]);
        first.manufacturer = Some("Signify".into());
        let a = reg.get_or_create("entry1", &first)?;
        assert_ne!(a.id, "");
        assert_eq!(a.manufacturer.as_deref(), Some("Signify"));
        assert!(a.config_entries.contains("entry1"));

        // a second call sharing the identifier merges (same id) and fills model
        let mut second = info(&[("hue", "0017")]);
        second.model = Some("LCT015".into());
        let b = reg.get_or_create("entry2", &second)?;
        assert_eq!(b.id, a.id);
        assert_eq!(b.model.as_deref(), Some("LCT015"));
        // earlier manufacturer is preserved through the merge
        assert_eq!(b.manufacturer.as_deref(), Some("Signify"));
        // both config entries are now recorded
        assert!(b.config_entries.contains("entry1"));
        assert!(b.config_entries.contains("entry2"));
        // only one device exists
        assert_eq!(reg.list().len(), 1);
        Ok(())
    }

    #[test]
    fn distinct_identity_creates_distinct_devices() -> TestResult {
        let reg = DeviceRegistry::new();
        let a = reg.get_or_create("e", &info(&[("hue", "a")]))?;
        let b = reg.get_or_create("e", &info(&[("hue", "b")]))?;
        assert_ne!(a.id, b.id);
        assert_eq!(reg.list().len(), 2);
        Ok(())
    }

    #[test]
    fn identity_less_hint_is_rejected() -> TestResult {
        let reg = DeviceRegistry::new();
        assert_eq!(
            reg.get_or_create("e", &DeviceInfo::default())
                .err()
                .ok_or("expected an error")?,
            DeviceError::NoIdentity
        );
        Ok(())
    }

    #[test]
    fn via_device_resolves_to_parent_id() -> TestResult {
        let reg = DeviceRegistry::new();
        let bridge = reg.get_or_create("e", &info(&[("hue", "bridge")]))?;
        let mut bulb = info(&[("hue", "bulb1")]);
        bulb.via_device = Some(("hue".into(), "bridge".into()));
        let child = reg.get_or_create("e", &bulb)?;
        assert_eq!(child.via_device_id.as_deref(), Some(bridge.id.as_str()));
        Ok(())
    }

    #[test]
    fn get_device_matches_on_connection() -> TestResult {
        let reg = DeviceRegistry::new();
        let mut di = info(&[("zwave", "node5")]);
        di.connections = vec![("mac".into(), "aa:bb".into())];
        let d = reg.get_or_create("e", &di)?;
        let conn = BTreeSet::from([("mac".to_owned(), "aa:bb".to_owned())]);
        assert_eq!(
            reg.get_device(&BTreeSet::new(), &conn).map(|x| x.id),
            Some(d.id)
        );
        // unknown identity → None
        assert!(reg.get_device(&BTreeSet::new(), &BTreeSet::new()).is_none());
        Ok(())
    }

    #[test]
    fn update_area_and_name_by_user_and_display_name() -> TestResult {
        let reg = DeviceRegistry::new();
        let mut di = info(&[("hue", "x")]);
        di.name = Some("Hue lamp 1".into());
        let d = reg.get_or_create("e", &di)?;
        assert_eq!(d.display_name(), Some("Hue lamp 1"));

        let changes = DeviceUpdate {
            area_id: Some(Some("living_room".into())),
            name_by_user: Some(Some("Reading lamp".into())),
            ..DeviceUpdate::default()
        };
        let u = reg.update(&d.id, changes)?;
        assert_eq!(u.area_id.as_deref(), Some("living_room"));
        // user name now wins
        assert_eq!(u.display_name(), Some("Reading lamp"));
        assert_eq!(reg.devices_for_area("living_room").len(), 1);

        // unknown id errors
        assert_eq!(
            reg.update("ghost", DeviceUpdate::default())
                .err()
                .ok_or("expected an error")?,
            DeviceError::UnknownId("ghost".into())
        );
        Ok(())
    }

    #[test]
    fn remove_device() -> TestResult {
        let reg = DeviceRegistry::new();
        let d = reg.get_or_create("e", &info(&[("hue", "x")]))?;
        assert!(reg.remove(&d.id).is_some());
        assert!(reg.get(&d.id).is_none());
        assert!(reg.remove(&d.id).is_none());
        Ok(())
    }
}
