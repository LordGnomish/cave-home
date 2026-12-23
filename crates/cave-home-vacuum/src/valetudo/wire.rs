// SPDX-License-Identifier: Apache-2.0
//! The answers of Valetudo's REST interface, as far as they are used
//! (`backend/lib/webserver`). What has another form is an error of that answer
//! alone.

use super::facts::{Can, MOST, Part, Quiet, Room, Told, Unit, is_id};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// `valetudo`
#[derive(Deserialize)]
pub struct Valetudo {
    #[serde(rename = "systemId")]
    pub system_id: String,
}

/// `valetudo/version`
#[derive(Deserialize)]
pub struct Version {
    pub release: String,
}

/// `valetudo/config/customizations`
#[derive(Deserialize)]
pub struct Customizations {
    #[serde(rename = "friendlyName", default)]
    pub friendly_name: String,
}

/// `valetudo/config/interfaces/mqtt`: only by which topic it is known there.
#[derive(Deserialize)]
pub struct MqttInterface {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub identity: Identity,
    #[serde(default)]
    pub customizations: MqttCustomizations,
}

#[derive(Deserialize, Default)]
pub struct Identity {
    #[serde(default)]
    pub identifier: String,
}

#[derive(Deserialize, Default)]
pub struct MqttCustomizations {
    #[serde(rename = "topicPrefix", default)]
    pub topic_prefix: String,
}

impl MqttInterface {
    /// Its topic. What is empty is as Valetudo has it without a setting
    /// (`MqttController.js`).
    pub fn topic(&self, system_id: &str) -> Option<String> {
        let or = |text: &str, usual: &str| match text {
            "" => usual.to_owned(),
            text => text.to_owned(),
        };
        let prefix = or(&self.customizations.topic_prefix, "valetudo");
        let identifier = or(&self.identity.identifier, system_id);
        self.enabled.then(|| format!("{prefix}/{identifier}"))
    }
}

/// `robot`
#[derive(Deserialize)]
pub struct Robot {
    #[serde(default)]
    pub manufacturer: String,
    #[serde(rename = "modelName", default)]
    pub model_name: String,
    #[serde(rename = "modelDetails", default)]
    pub details: ModelDetails,
}

#[derive(Deserialize, Default)]
pub struct ModelDetails {
    #[serde(rename = "supportedAttachments", default)]
    pub attachments: Vec<String>,
    #[serde(rename = "supportedDockComponents", default)]
    pub dock_parts: Vec<String>,
}

/// The words of a list that can be one.
pub fn words(list: Vec<String>) -> impl Iterator<Item = String> {
    list.into_iter().filter(|word| is_id(word)).take(MOST)
}

/// `MapSegmentationCapability/properties`
#[derive(Deserialize)]
pub struct AboutRooms {
    #[serde(rename = "iterationCount")]
    pub rounds: Option<Rounds>,
    #[serde(rename = "customOrderSupport", default)]
    pub in_order: bool,
}

#[derive(Deserialize)]
pub struct Rounds {
    pub max: u32,
}

/// `MapSegmentationCapability`
#[derive(Deserialize)]
pub struct Segment {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

pub fn rooms(segments: Vec<Segment>) -> Vec<Room> {
    let rooms = segments.into_iter().take(MOST);
    rooms
        .filter_map(|segment| Room::new(&segment.id, segment.name.as_deref()))
        .collect()
}

/// `ConsumableMonitoringCapability/properties`
#[derive(Deserialize)]
pub struct AboutConsumables {
    #[serde(rename = "availableConsumables", default)]
    pub consumables: Vec<AboutConsumable>,
}

#[derive(Deserialize)]
pub struct AboutConsumable {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "subType", default)]
    pub which: Option<String>,
    pub unit: String,
}

impl AboutConsumables {
    pub fn into_parts(self) -> BTreeMap<Part, Unit> {
        let consumables = self.consumables.into_iter().take(MOST);
        consumables
            .filter_map(|one| {
                let unit = match one.unit.as_str() {
                    "percent" => Unit::Percent,
                    "minutes" => Unit::Minutes,
                    _ => return None,
                };
                Some((Part::new(&one.kind, one.which.as_deref())?, unit))
            })
            .collect()
    }
}

/// `ConsumableMonitoringCapability`
#[derive(Deserialize)]
pub struct Consumable {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "subType", default)]
    pub which: Option<String>,
    pub remaining: Remaining,
}

#[derive(Deserialize)]
pub struct Remaining {
    pub value: f64,
}

/// `value` as a whole number that is not below nothing.
pub fn whole(value: f64) -> Option<u64> {
    let whole = value.max(0.0).round();
    format!("{whole:.0}").parse().ok()
}

/// How much is left of the parts that it `can` tell about.
pub fn parts_left(consumables: Vec<Consumable>, can: &Can) -> BTreeMap<Part, u32> {
    let consumables = consumables.into_iter().take(MOST);
    consumables
        .filter_map(|one| {
            let part = Part::new(&one.kind, one.which.as_deref())?;
            let left = whole(one.remaining.value).and_then(|left| u32::try_from(left).ok())?;
            can.parts.contains_key(&part).then_some((part, left))
        })
        .collect()
}

/// `CurrentStatisticsCapability/properties`
#[derive(Deserialize)]
pub struct AboutStatistics {
    #[serde(rename = "availableStatistics", default)]
    pub statistics: Vec<String>,
}

/// `CurrentStatisticsCapability`
#[derive(Deserialize)]
pub struct Statistic {
    #[serde(rename = "type")]
    pub kind: String,
    pub value: f64,
}

impl Told {
    pub fn take_statistics(&mut self, statistics: Vec<Statistic>) {
        for statistic in statistics {
            match statistic.kind.as_str() {
                "area" => self.area = whole(statistic.value),
                "time" => self.time = whole(statistic.value),
                _ => {}
            }
        }
    }
}

/// `DoNotDisturbCapability`
#[derive(Deserialize)]
pub struct DndConfiguration {
    pub enabled: bool,
    pub start: DndTime,
    pub end: DndTime,
}

#[derive(Deserialize)]
pub struct DndTime {
    pub hour: u16,
    pub minute: u16,
}

impl DndTime {
    /// Some robots call midnight 24:00
    /// (`RoborockDoNotDisturbCapability.convertTime`).
    fn minutes(&self) -> Option<u16> {
        if (self.hour, self.minute) == (24, 0) {
            return Some(0);
        }
        (self.hour < 24 && self.minute < 60).then(|| self.hour * 60 + self.minute)
    }
}

impl DndConfiguration {
    pub fn into_quiet(self) -> Option<Quiet> {
        Some(Quiet {
            is_on: self.enabled,
            from: self.start.minutes()?,
            until: self.end.minutes()?,
        })
    }
}

/// `CarpetModeControlCapability` and all others that are on or off
#[derive(Deserialize)]
pub struct Toggle {
    pub enabled: bool,
}

/// `events`, as a list; on a broker the same by their ids.
pub fn is_bin_full<'e>(events: impl IntoIterator<Item = &'e Value>) -> bool {
    events
        .into_iter()
        .any(|event| event["__class"] == "DustBinFullValetudoEvent" && event["processed"] != true)
}
