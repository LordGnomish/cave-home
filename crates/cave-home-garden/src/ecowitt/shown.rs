// SPDX-License-Identifier: Apache-2.0
//! The entities of one station in the home.

use super::message::Station;
use super::worked_out::Reading;
use super::{LOG, PLATFORM};
use crate::Lang;
use cave_home_hub::{DeviceInfo, Home, NewEntity, OwnEntity, Refused};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::time::Instant;

/// What the home has of a station.
#[derive(Default)]
pub struct Shown(BTreeMap<String, Entity>);

struct Entity {
    /// `None` if the home cannot have it, or somebody has removed it.
    own: Option<OwnEntity>,
    /// When the station has said something about it last. `None` if that is too long
    /// ago.
    heard: Option<Instant>,
}

impl Shown {
    /// Show `readings`, which `station` has said `now`.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn show(
        &mut self,
        home: &Home,
        station: &Station,
        name: &str,
        language: Lang,
        readings: Vec<Reading>,
        now: Instant,
    ) -> Result<(), Refused> {
        for reading in readings {
            let entity = match self.0.entry(reading.key.clone()) {
                std::collections::btree_map::Entry::Occupied(there) => there.into_mut(),
                std::collections::btree_map::Entry::Vacant(place) => {
                    let own = add(home, station, name, language, &reading)?;
                    place.insert(Entity { own, heard: None })
                }
            };
            entity.heard = Some(now);
            let Some(own) = &entity.own else { continue };
            let state = reading.state.as_deref().unwrap_or("unknown");
            match own.report(state, reading.what.attributes()) {
                Err(Refused::Removed(_)) => entity.own = None,
                said => said?,
            }
        }
        Ok(())
    }

    /// What was heard of `so_long` before `now` or earlier is not available.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hide_silent(&mut self, now: Instant, so_long: Duration) -> Result<(), Refused> {
        for entity in self.0.values_mut() {
            if entity.heard.is_some_and(|heard| heard + so_long <= now) {
                entity.hide()?;
            }
        }
        Ok(())
    }

    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hide(&mut self) -> Result<(), Refused> {
        self.0.values_mut().try_for_each(Entity::hide)
    }

    /// When the first of what is available was heard.
    pub fn first(&self) -> Option<Instant> {
        self.0.values().filter_map(|entity| entity.heard).min()
    }
}

impl Entity {
    fn hide(&mut self) -> Result<(), Refused> {
        self.heard = None;
        let Some(own) = &self.own else { return Ok(()) };
        match own.set_available(false) {
            Err(Refused::Removed(_)) => self.own = None,
            said => said?,
        }
        Ok(())
    }
}

/// The device is called as its model, as in the original, unless it has a name.
fn add(
    home: &Home,
    station: &Station,
    name: &str,
    language: Lang,
    reading: &Reading,
) -> Result<Option<OwnEntity>, Refused> {
    let name_of_it = reading.name.text(language, reading.channel);
    let entity = NewEntity {
        platform: PLATFORM.to_owned(),
        unique_id: format!("{}-{}", station.key, reading.key),
        domain: reading.what.domain().to_owned(),
        name: format!("{name} {name_of_it}"),
        device: Some(DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), station.key.clone())],
            manufacturer: Some("Ecowitt".to_owned()),
            model: Some(station.model.clone()),
            name: Some(name.to_owned()),
            sw_version: station.version.clone(),
            ..DeviceInfo::default()
        }),
    };
    match home.add(entity, None) {
        Ok(own) => Ok(Some(own)),
        Err(Refused::Stopped) => Err(Refused::Stopped),
        Err(error) => {
            tracing::warn!(
                target: LOG,
                "`{name} {name_of_it}` is left out: {error} — start your home again, and update it \
                 if that does not help"
            );
            Ok(None)
        }
    }
}
