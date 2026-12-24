// SPDX-License-Identifier: Apache-2.0
//! Which device the settings mean with a name.
//!
//! The household writes the names of the app. A box that has started anew can
//! have others for a while, and somebody can change them in the app. What the
//! settings say belongs to the motor all the same, so its address is remembered
//! from the first time on that the name was there.

use super::said::Device;
use super::things::Wish;
use std::collections::{BTreeMap, BTreeSet};

/// What the household says of its devices, and whom it means.
#[derive(Debug, Default)]
pub struct Names {
    /// By the name in the app, or the address of a device.
    wishes: BTreeMap<String, Wish>,
    /// The name in the settings that a device had last, by its address.
    known: BTreeMap<String, String>,
    /// The names of which somebody has said that they are not there.
    told: BTreeSet<String>,
}

/// A name in the settings that no device has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    pub name: String,
    /// What the box calls the device now that is meant, `None` if nobody knows
    /// of one.
    pub now: Option<String>,
}

impl Names {
    /// `known` is what was remembered. What the settings do not say any more is
    /// forgotten.
    pub fn new(wishes: BTreeMap<String, Wish>, mut known: BTreeMap<String, String>) -> Self {
        known.retain(|_, name| wishes.contains_key(name));
        Self {
            wishes,
            known,
            told: BTreeSet::new(),
        }
    }

    /// What the household says of `device`. The name it has now goes first.
    pub fn wish(&self, device: &Device) -> Wish {
        let before = || self.known.get(&device.url);
        self.wishes
            .get(&device.label)
            .or_else(|| self.wishes.get(&device.url))
            .or_else(|| self.wishes.get(before()?))
            .cloned()
            .unwrap_or_default()
    }

    /// These are the devices, with the names they have now.
    pub fn learn(&mut self, devices: &[Device]) {
        let has_name = |url: &str, name: &str| {
            let mut devices = devices.iter();
            devices.any(|one| one.url == url && one.label == name)
        };
        for device in devices {
            let name = &device.label;
            if !self.wishes.contains_key(name) || self.known.get(&device.url) == Some(name) {
                continue;
            }
            // Another device had the name before, and it is meant no longer. Two
            // that have it now are both meant.
            self.known
                .retain(|url, known| known != name || has_name(url, name));
            self.known.insert(device.url.clone(), name.clone());
        }
    }

    /// Forget the names of those of `devices` that have another one now, while
    /// another device has theirs. Returns these names, each with what the device
    /// is called now.
    pub fn let_go(&mut self, devices: &[Device]) -> Vec<(String, String)> {
        let mut gone = Vec::new();
        for device in devices {
            let is_of_another = |name: &String| {
                let mut devices = devices.iter();
                *name != device.label && devices.any(|one| one.label == *name)
            };
            if self.known.get(&device.url).is_some_and(is_of_another) {
                let name = self.known.remove(&device.url).unwrap_or_default();
                gone.push((name, device.label.clone()));
            }
        }
        gone
    }

    /// The name that each device had last, by its address.
    pub const fn known(&self) -> &BTreeMap<String, String> {
        &self.known
    }

    /// The names that none of `devices` has, each of them once until it is there
    /// again.
    pub fn missing(&mut self, devices: &[Device]) -> Vec<Missing> {
        let is_there = |name: &str| {
            let mut devices = devices.iter();
            devices.any(|one| one.label == name || one.url == name)
        };
        let missing: BTreeSet<String> = self
            .wishes
            .keys()
            .filter(|name| !is_there(name))
            .cloned()
            .collect();
        let new = missing.difference(&self.told).map(|name| {
            let is_meant = |device: &&Device| self.known.get(&device.url) == Some(name);
            Missing {
                name: name.clone(),
                now: devices.iter().find(is_meant).map(|one| one.label.clone()),
            }
        });
        let new = new.collect();
        self.told = missing;
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeviceClass;
    use crate::somfy::said::Setup;
    use serde_json::json;

    type TestResult = Result<(), &'static str>;

    fn devices(names: &[(&str, &str)]) -> Result<Vec<Device>, &'static str> {
        let devices: Vec<_> = names
            .iter()
            .map(|(url, label)| json!({ "deviceURL": format!("rts://1/{url}"), "label": label }))
            .collect();
        let setup = Setup::read(&json!({ "devices": devices })).ok_or("no setup")?;
        Ok(setup.devices)
    }

    fn wishes(names: &[&str]) -> BTreeMap<String, Wish> {
        let wish = |name: &str| Wish {
            name: Some(format!("The {name}")),
            class: Some(DeviceClass::Awning),
            ..Wish::default()
        };
        names
            .iter()
            .map(|name| ((*name).to_owned(), wish(name)))
            .collect()
    }

    /// What the settings call each of `devices`.
    fn called(names: &Names, devices: &[Device]) -> Vec<String> {
        let called = devices.iter().map(|one| names.wish(one).name);
        called.map(Option::unwrap_or_default).collect()
    }

    #[test]
    fn a_motor_keeps_what_the_settings_say_of_it() -> TestResult {
        let mut names = Names::new(wishes(&["A", "B"]), BTreeMap::new());
        names.learn(&devices(&[("1", "A"), ("2", "B"), ("3", "C")])?);
        let now = devices(&[("1", "RTS 1"), ("2", "B"), ("3", "C")])?;
        names.learn(&now);
        assert_eq!(called(&names, &now), ["The A", "The B", ""]);
        // Also after the next start of the home.
        let names = Names::new(wishes(&["A", "B"]), names.known().clone());
        assert_eq!(called(&names, &now), ["The A", "The B", ""]);
        // What the settings do not say any more is over.
        let names = Names::new(wishes(&["B"]), names.known().clone());
        assert_eq!(called(&names, &now), ["", "The B", ""]);
        assert_eq!(names.known().len(), 1);
        Ok(())
    }

    #[test]
    fn a_name_belongs_to_the_device_that_has_it_now() -> TestResult {
        let mut names = Names::new(wishes(&["A", "B"]), BTreeMap::new());
        names.learn(&devices(&[("1", "A"), ("2", "B")])?);
        // Somebody has given both another name in the app.
        let now = devices(&[("1", "Old"), ("2", "A")])?;
        names.learn(&now);
        assert_eq!(called(&names, &now), ["", "The A"]);
        // And has changed them round.
        let now = devices(&[("1", "A"), ("2", "B")])?;
        names.learn(&now);
        assert_eq!(called(&names, &now), ["The A", "The B"]);
        Ok(())
    }

    /// Two motors of one awning can have one name, and come back one by one.
    #[test]
    fn two_devices_with_one_name_are_both_meant() -> TestResult {
        let mut names = Names::new(wishes(&["A"]), BTreeMap::new());
        names.learn(&devices(&[("1", "A"), ("2", "A")])?);
        for now in [
            devices(&[("1", "A"), ("2", "RTS 2")])?,
            devices(&[("1", "RTS 1"), ("2", "A")])?,
        ] {
            names.learn(&now);
            assert_eq!(called(&names, &now), ["The A", "The A"]);
        }
        Ok(())
    }

    #[test]
    fn a_name_that_is_not_there_is_told_once() -> TestResult {
        let mut names = Names::new(wishes(&["A", "B", "rts://1/3"]), BTreeMap::new());
        let all = devices(&[("1", "A"), ("2", "B"), ("3", "C")])?;
        names.learn(&all);
        assert_eq!(names.missing(&all), []);
        let now = devices(&[("1", "RTS 1"), ("3", "C")])?;
        names.learn(&now);
        let missing = |name: &str, now: Option<&str>| Missing {
            name: name.to_owned(),
            now: now.map(str::to_owned),
        };
        let expected = [missing("A", Some("RTS 1")), missing("B", None)];
        assert_eq!(names.missing(&now), expected);
        assert_eq!(names.missing(&now), []);
        // It was there again, and goes away once more.
        assert_eq!(names.missing(&all), []);
        assert_eq!(names.missing(&now), expected);
        Ok(())
    }
}
