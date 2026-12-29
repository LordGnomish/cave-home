// SPDX-License-Identifier: Apache-2.0
//! What an adapter shows in the home, in the form Home Assistant gives it
//! (`components/{sensor,binary_sensor,number,select}`).

use cave_home_hub::{Attributes, Control, DeviceInfo, Home, NewEntity, OwnEntity, Refused};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};

/// The language of the names an adapter gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    De,
    Tr,
}

/// A name in the three languages of the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Name {
    pub en: &'static str,
    pub de: &'static str,
    pub tr: &'static str,
}

impl Name {
    #[must_use]
    pub const fn new(en: &'static str, de: &'static str, tr: &'static str) -> Self {
        Self { en, de, tr }
    }

    #[must_use]
    pub const fn text(self, language: Lang) -> &'static str {
        match language {
            Lang::En => self.en,
            Lang::De => self.de,
            Lang::Tr => self.tr,
        }
    }
}

/// What a sensor measures or says, with its class and its unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Power, in W.
    Power,
    /// A counter of energy that only goes up, or begins again at 0, in kWh.
    Energy,
    /// Energy since a moment that `last_reset` names, in kWh.
    EnergySince,
    /// Energy nobody has counted, a forecast, in kWh.
    EnergyExpected,
    /// In V.
    Voltage,
    /// In A.
    Current,
    /// In Hz.
    Frequency,
    /// In °C.
    Temperature,
    /// How full a battery is, in %.
    Charge,
    /// A part of a whole, in %.
    Share,
    /// A moment.
    Moment,
    /// One of a few words, which the attribute `options` lists.
    Word(&'static [&'static str]),
    /// Something else that is measured: its class and its unit as Home Assistant
    /// has them, empty for what has none.
    Measured {
        class: &'static str,
        unit: &'static str,
    },
    /// Whether something is wrong (`binary_sensor`).
    Problem,
    /// Whether a device can be reached (`binary_sensor`).
    Reachable,
    /// Something to choose from: the adapter says from what (`select`).
    Choice,
    /// A number that can be set: the adapter says in which limits (`number`).
    Setting,
}

impl Kind {
    /// What it is in the home.
    #[must_use]
    pub const fn domain(self) -> &'static str {
        match self {
            Self::Problem | Self::Reachable => "binary_sensor",
            Self::Choice => "select",
            Self::Setting => "number",
            _ => "sensor",
        }
    }

    /// The attributes that every state of it has.
    #[must_use]
    pub fn attributes(self) -> Attributes {
        let (class, unit, counts) = match self {
            Self::Power => ("power", "W", "measurement"),
            Self::Energy => ("energy", "kWh", "total_increasing"),
            Self::EnergySince => ("energy", "kWh", "total"),
            Self::EnergyExpected => ("energy", "kWh", ""),
            Self::Voltage => ("voltage", "V", "measurement"),
            Self::Current => ("current", "A", "measurement"),
            Self::Frequency => ("frequency", "Hz", "measurement"),
            Self::Temperature => ("temperature", "°C", "measurement"),
            Self::Charge => ("battery", "%", "measurement"),
            Self::Share => ("", "%", "measurement"),
            Self::Moment => ("timestamp", "", ""),
            Self::Word(_) => ("enum", "", ""),
            Self::Measured { class, unit } => (class, unit, "measurement"),
            Self::Problem => ("problem", "", ""),
            Self::Reachable => ("connectivity", "", ""),
            Self::Choice | Self::Setting => ("", "", ""),
        };
        let texts = [
            ("device_class", class),
            ("unit_of_measurement", unit),
            ("state_class", counts),
        ];
        let mut attributes: Attributes = texts
            .into_iter()
            .filter(|(_, text)| !text.is_empty())
            .map(|(name, text)| (name.to_owned(), json!(text)))
            .collect();
        if let Self::Word(options) = self {
            attributes.insert("options".to_owned(), json!(options));
        }
        attributes
    }
}

/// A value as a state has it: up to three places behind the point. `None` for
/// what is no number.
#[must_use]
pub fn number(value: f64) -> Option<String> {
    let rounded = (value * 1000.0).round() / 1000.0;
    // Not `-0`.
    let rounded = if rounded == 0.0 { 0.0 } else { rounded };
    rounded.is_finite().then(|| rounded.to_string())
}

/// A moment as a state has it, in UTC.
#[must_use]
pub fn moment(moment: OffsetDateTime) -> Option<String> {
    let format = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]+00:00");
    moment.to_offset(UtcOffset::UTC).format(format).ok()
}

/// `on` or `off`.
#[must_use]
pub fn on_off(is_on: bool) -> String {
    if is_on { "on" } else { "off" }.to_owned()
}

/// One thing to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thing {
    /// What tells it from all others of its adapter and its domain, for ever.
    pub unique_id: String,
    pub kind: Kind,
    /// Its name behind that of the device.
    pub name: String,
}

/// The entities of one adapter.
///
/// Each is added when it is shown for the first time, and again when its name
/// has changed. One that is as it was is not reported again, and one that
/// somebody has removed from the home stays away until the next start.
#[derive(Debug)]
pub struct Board {
    home: Home,
    platform: &'static str,
    /// What has been added, by domain and unique id.
    added: BTreeMap<(&'static str, String), Added>,
}

#[derive(Debug)]
struct Added {
    entity: OwnEntity,
    name: String,
    /// What the home has, `None` if it is not available.
    last: Option<(String, Attributes)>,
}

impl Board {
    #[must_use]
    pub const fn new(home: Home, platform: &'static str) -> Self {
        Self {
            home,
            platform,
            added: BTreeMap::new(),
        }
    }

    #[must_use]
    pub const fn home(&self) -> &Home {
        &self.home
    }

    /// Whether `thing` has been shown before.
    #[must_use]
    pub fn has(&self, thing: &Thing) -> bool {
        let key = (thing.kind.domain(), thing.unique_id.clone());
        self.added.contains_key(&key)
    }

    /// Show `thing` of `device`: `state`, or that it is unknown, and `more`
    /// next to the attributes of its kind.
    ///
    /// # Errors
    /// The home has stopped, or `device` has nothing to tell it by.
    pub fn show(
        &mut self,
        device: &DeviceInfo,
        thing: &Thing,
        state: Option<&str>,
        more: Attributes,
    ) -> Result<(), Refused> {
        self.show_with(device, thing, state, more, None)
    }

    /// The same for something that can be set: `way` is the way to it. The
    /// limits and the options the home goes by are in `more`.
    ///
    /// # Errors
    /// As for [`show`](Self::show).
    pub fn show_with(
        &mut self,
        device: &DeviceInfo,
        thing: &Thing,
        state: Option<&str>,
        more: Attributes,
        way: Option<Arc<dyn Control>>,
    ) -> Result<(), Refused> {
        let Thing {
            unique_id,
            kind,
            name,
        } = thing;
        let key = (kind.domain(), unique_id.clone());
        let device_name = device.name.as_ref();
        let name = device_name.map_or_else(|| name.clone(), |device| format!("{device} {name}"));
        let mut attributes = kind.attributes();
        attributes.extend(more);
        let now = (state.unwrap_or("unknown").to_owned(), attributes);
        let known = self.added.get(&key);
        if known.is_some_and(|added| added.entity.id().is_none()) {
            return Ok(());
        }
        let known = self.added.remove(&key);
        let known = known.filter(|added| added.name == name);
        let mut added = if let Some(added) = known {
            added
        } else {
            let entity = NewEntity {
                platform: self.platform.to_owned(),
                unique_id: unique_id.clone(),
                domain: kind.domain().to_owned(),
                name: name.clone(),
                device: Some(device.clone()),
            };
            Added {
                entity: self.home.add(entity, way)?,
                name,
                last: None,
            }
        };
        if added.last.as_ref() != Some(&now) {
            let (state, attributes) = &now;
            is_there(added.entity.report(state, attributes.clone()))?;
            added.last = Some(now);
        }
        self.added.insert(key, added);
        Ok(())
    }

    /// Have everything whose unique id begins with `prefix` not available.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn take_away(&mut self, prefix: &str) -> Result<(), Refused> {
        self.take_away_if(|unique_id| unique_id.starts_with(prefix))
    }

    /// Have what `is_meant` says of the unique id not available.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn take_away_if(&mut self, is_meant: impl Fn(&str) -> bool) -> Result<(), Refused> {
        for ((_, unique_id), added) in &mut self.added {
            if is_meant(unique_id) && added.last.is_some() {
                is_there(added.entity.set_available(false))?;
                added.last = None;
            }
        }
        Ok(())
    }
}

/// That somebody has removed an entity is no reason to end.
fn is_there(answer: Result<(), Refused>) -> Result<(), Refused> {
    match answer {
        Err(Refused::Removed(_)) => Ok(()),
        answer => answer,
    }
}

/// The number a state of the home stands for, in W for power and in kWh for
/// energy. `None` if there is none, or in a unit that is not known.
#[must_use]
pub fn read_number(state: &str, attributes: &Attributes) -> Option<f64> {
    let value: f64 = state.trim().parse().ok()?;
    let unit = attributes
        .get("unit_of_measurement")
        .and_then(Value::as_str)?;
    let factor = match unit {
        "W" | "kWh" => 1.0,
        "kW" | "MWh" => 1000.0,
        "MW" => 1_000_000.0,
        "mW" | "Wh" => 0.001,
        _ => return None,
    };
    let value = value * factor;
    value.is_finite().then_some(value)
}

/// A text a device has said, for a name: one line, no more than 64 letters,
/// `None` if nothing is left.
#[must_use]
pub fn tidy(text: &str) -> Option<String> {
    let text: String = text
        .chars()
        .map(|letter| if letter.is_control() { ' ' } else { letter })
        .collect();
    let text: String = text.trim().chars().take(64).collect();
    let text = text.trim_end();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{Kind, moment, number, on_off, read_number, tidy};
    use cave_home_hub::Attributes;
    use serde_json::json;
    use time::macros::datetime;

    #[test]
    fn a_moment_is_written_in_utc() {
        assert_eq!(
            moment(datetime!(2021-06-21 13:05:59.9 +2)).as_deref(),
            Some("2021-06-21T11:05:59+00:00")
        );
    }

    #[test]
    fn a_number_has_no_more_places_than_it_needs() {
        assert_eq!(number(230.100_000_000_000_02).as_deref(), Some("230.1"));
        assert_eq!(number(7500.0).as_deref(), Some("7500"));
        assert_eq!(number(-0.000_1).as_deref(), Some("0"));
        assert_eq!(number(12.345_678).as_deref(), Some("12.346"));
        assert_eq!(number(f64::NAN), None);
        assert_eq!(number(f64::INFINITY), None);
    }

    #[test]
    fn the_classes_and_units_are_those_of_home_assistant() {
        let energy = Kind::Energy.attributes();
        assert_eq!(
            json!(energy),
            json!({
                "device_class": "energy",
                "state_class": "total_increasing",
                "unit_of_measurement": "kWh",
            })
        );
        assert_eq!(
            json!(Kind::Word(&["off", "sleeping"]).attributes()),
            json!({ "device_class": "enum", "options": ["off", "sleeping"] })
        );
        let (class, unit) = ("carbon_dioxide", "ppm");
        assert_eq!(
            json!(Kind::Measured { class, unit }.attributes()),
            json!({
                "device_class": "carbon_dioxide",
                "state_class": "measurement",
                "unit_of_measurement": "ppm",
            })
        );
        let (class, unit) = ("", "");
        assert_eq!(
            json!(Kind::Measured { class, unit }.attributes()),
            json!({ "state_class": "measurement" })
        );
        assert_eq!(Kind::Problem.domain(), "binary_sensor");
        assert_eq!(Kind::Choice.domain(), "select");
        assert_eq!(Kind::Setting.domain(), "number");
        assert_eq!(Kind::Power.domain(), "sensor");
        assert_eq!([on_off(true), on_off(false)], ["on", "off"]);
    }

    #[test]
    fn a_state_is_read_in_its_unit() {
        let read = |state: &str, unit: &str| {
            let unit = ("unit_of_measurement".to_owned(), json!(unit));
            read_number(state, &Attributes::from([unit]))
        };
        assert_eq!(read("1.5", "kW"), Some(1500.0));
        assert_eq!(read("-20", "W"), Some(-20.0));
        assert_eq!(read("2500", "Wh"), Some(2.5));
        assert_eq!(read("3", "MWh"), Some(3000.0));
        assert_eq!(read("0.002", "MW"), Some(2000.0));
        assert_eq!(read("2000", "mW"), Some(2.0));
        assert_eq!(read("3", "°C"), None);
        assert_eq!(read("unavailable", "W"), None);
        assert_eq!(read("NaN", "W"), None);
        assert_eq!(read_number("3", &Attributes::new()), None);
    }

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(tidy(" Roof\n south ").as_deref(), Some("Roof  south"));
        assert_eq!(tidy("\0\0"), None);
        assert_eq!(
            tidy(&"ü".repeat(100)).map(|name| name.chars().count()),
            Some(64)
        );
    }
}
