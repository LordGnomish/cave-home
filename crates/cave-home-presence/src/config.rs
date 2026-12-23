// SPDX-License-Identifier: Apache-2.0
//! What the program says about the home, its zones and the people in it.

use crate::PresenceError;
use crate::view::DEVICE_TRACKER;
use cave_home_automation::place::{Circle, Place};
use cave_home_automation::rules::{DEFAULT_RADIUS, Problem, zones_from_text};
use std::collections::BTreeSet;
use std::time::Duration;

/// How long somebody counts as at home after their phone was seen last, if
/// nobody says it (`DEFAULT_CONSIDER_HOME`, `components/device_tracker/const.py`,
/// release 2026.5.2).
pub const DEFAULT_CONSIDER_HOME: Duration = Duration::from_secs(180);

/// The settings.
#[derive(Debug, Clone, PartialEq)]
pub struct PresenceConfig {
    /// Where the home is. Without it there is no sun, and nobody is at home by
    /// their position; who is in the network of the home is at home all the
    /// same.
    pub place: Option<Place>,
    /// How far around that place somebody is at home, in metres.
    pub radius: f64,
    /// The other zones. One that is called `Home` takes the place of the one
    /// around the home. There is to be only one of them: with a second one nobody
    /// can tell the two apart, because somebody's state is the name of a zone.
    pub zones: Vec<Zone>,
    /// The phones, and whatever else people carry, that are
    /// [reported](crate::Presence::report) here. Devices that another adapter
    /// shows in the home itself do not belong here.
    pub phones: Vec<Phone>,
    pub people: Vec<Person>,
}

impl Default for PresenceConfig {
    /// A home without a place, and nobody in it.
    fn default() -> Self {
        Self {
            place: None,
            radius: DEFAULT_RADIUS,
            zones: Vec::new(),
            phones: Vec::new(),
            people: Vec::new(),
        }
    }
}

/// A place with a name: the school, the office.
#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub name: String,
    pub circle: Circle,
    /// Nobody is said to be there. Only rules ask for it.
    pub is_passive: bool,
}

impl Zone {
    /// The zone `name` with `radius` metres around a point.
    ///
    /// # Errors
    /// There is no such point, or no such radius, or no name.
    pub fn new(
        name: &str,
        latitude: f64,
        longitude: f64,
        radius: f64,
    ) -> Result<Self, PresenceError> {
        let zone = Self {
            name: name.to_owned(),
            circle: Circle {
                latitude,
                longitude,
                radius,
            },
            is_passive: false,
        };
        zone.check()?;
        Ok(zone)
    }

    /// The zones in a text, as Home Assistant has them in a
    /// `configuration.yaml`: the list behind `zone:`, or that list alone.
    ///
    /// # Errors
    /// Everything a person has to change in the text.
    pub fn from_text(text: &str) -> Result<Vec<Self>, Vec<Problem>> {
        let zones = zones_from_text(text)?.zones.into_iter();
        Ok(zones
            .map(|zone| Self {
                name: zone.name,
                circle: zone.circle,
                is_passive: zone.is_passive,
            })
            .collect())
    }

    fn check(&self) -> Result<(), PresenceError> {
        Place::new(self.circle.latitude, self.circle.longitude, 0.0)?;
        if self.name.trim().is_empty() {
            return Err(PresenceError::ZoneWithoutName);
        }
        if !self.circle.radius.is_finite() || self.circle.radius < 0.0 {
            return Err(PresenceError::ZoneRadius);
        }
        Ok(())
    }
}

/// A phone, or something else that is where its owner is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phone {
    /// It is `device_tracker.<id>` in the home: small letters, digits and `_`.
    pub id: String,
    pub name: String,
    /// How long it can be out of the network and count as there. A phone that
    /// sleeps is not gone. It cannot be nothing at all.
    pub consider_home: Duration,
}

impl Phone {
    /// A phone that can sleep for [`DEFAULT_CONSIDER_HOME`].
    #[must_use]
    pub fn new(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            consider_home: DEFAULT_CONSIDER_HOME,
        }
    }
}

/// Somebody who lives here, or is here often.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// They are `person.<id>` in the home: small letters, digits and `_`.
    pub id: String,
    pub name: String,
    /// The ids of their devices in the home, `device_tracker.ayse_phone` say:
    /// the [phones](PresenceConfig::phones) here, and those of other adapters.
    pub devices: Vec<String>,
    /// Whether the home may know where they are. That is for each person to
    /// decide, so there is no default.
    pub is_followed: bool,
}

impl PresenceConfig {
    pub(crate) fn check(&self) -> Result<(), PresenceError> {
        if !self.radius.is_finite() || self.radius <= 0.0 {
            return Err(PresenceError::HomeRadius);
        }
        for zone in &self.zones {
            zone.check()?;
        }
        all_different(self.phones.iter().map(|phone| &phone.id))?;
        all_different(self.people.iter().map(|person| &person.id))?;
        let restless = |phone: &&Phone| phone.consider_home.is_zero();
        if let Some(phone) = self.phones.iter().find(restless) {
            return Err(PresenceError::NeverAtHome(phone.id.clone()));
        }
        let devices = self.people.iter().flat_map(|person| &person.devices);
        for device in devices {
            let is_device = device
                .split_once('.')
                .is_some_and(|(domain, id)| domain == DEVICE_TRACKER && is_id(id));
            if !is_device {
                return Err(PresenceError::Device(device.clone()));
            }
        }
        Ok(())
    }
}

fn is_id(id: &str) -> bool {
    let is_letter = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    !id.is_empty() && id.bytes().all(is_letter)
}

fn all_different<'a>(ids: impl Iterator<Item = &'a String>) -> Result<(), PresenceError> {
    let mut seen = BTreeSet::new();
    for id in ids {
        if !is_id(id) {
            return Err(PresenceError::Id(id.clone()));
        }
        if !seen.insert(id) {
            return Err(PresenceError::SameId(id.clone()));
        }
    }
    Ok(())
}
