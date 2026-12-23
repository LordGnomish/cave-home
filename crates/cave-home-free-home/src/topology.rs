// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! The typed free@home topology and the "get-all" parser.
//!
//! The System Access Point exposes its whole installation as one big devices
//! tree (the "get-all" configuration response). cave-home parses that into a
//! strongly-typed [`SysAp`] → [`Device`] → [`Channel`] → [`Datapoint`] model
//! once, so downstream code walks typed structs rather than raw JSON.
//!
//! A device and each of its channels say by number which floor and which room
//! they are in, and the plan of the house has the names
//! (<https://developer.eu.mybuildings.abb.com/fah_local/concepts>). A room
//! number counts only on its floor. [`SysAp::place`] puts the two together.
//!
//! What cannot be read is left out, and the rest is there all the same: one
//! device that has something new about it does not hide the others.

use std::collections::BTreeMap;

use serde_json::{Map, Value as Json};

use crate::function::Function;
use crate::id::{ChannelId, DatapointId, DeviceSerial, Direction};
use crate::pairing::Pairing;

/// Why a get-all response failed to parse into a topology.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The JSON itself was malformed.
    Malformed(String),
    /// A required object/field was missing or the wrong type.
    Shape(String),
}

impl core::fmt::Display for ParseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Malformed(m) => write!(f, "malformed response: {m}"),
            Self::Shape(m) => write!(f, "unexpected response shape: {m}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// One datapoint in the typed tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Datapoint {
    pub id: DatapointId,
    pub pairing: Option<Pairing>,
    pub raw_pairing_id: u16,
    pub value: Option<String>,
}

/// A channel: a single function on a device, with its datapoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    id: ChannelId,
    function: Function,
    name: Option<String>,
    room: Option<String>,
    floor: Option<String>,
    datapoints: Vec<Datapoint>,
    parameters: BTreeMap<u16, String>,
}

impl Channel {
    /// Construct a channel with no datapoints (used in mapping tests + builders).
    #[must_use]
    pub const fn new(
        id: ChannelId,
        function: Function,
        room: Option<String>,
        floor: Option<String>,
    ) -> Self {
        Self {
            id,
            function,
            name: None,
            room,
            floor,
            datapoints: Vec::new(),
            parameters: BTreeMap::new(),
        }
    }

    #[must_use]
    pub const fn id(&self) -> ChannelId {
        self.id
    }

    #[must_use]
    pub const fn function(&self) -> Function {
        self.function
    }

    /// What the household calls it.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The number of its room, for [`SysAp::place`].
    #[must_use]
    pub fn room(&self) -> Option<&str> {
        self.room.as_deref()
    }

    /// The number of its floor, for [`SysAp::place`].
    #[must_use]
    pub fn floor(&self) -> Option<&str> {
        self.floor.as_deref()
    }

    #[must_use]
    pub fn datapoints(&self) -> &[Datapoint] {
        &self.datapoints
    }

    /// The first datapoint carrying a given pairing role, if any.
    #[must_use]
    pub fn datapoint_for(&self, pairing: Pairing) -> Option<&Datapoint> {
        self.datapoints.iter().find(|d| d.pairing == Some(pairing))
    }

    /// Where to write a command with this meaning.
    #[must_use]
    pub fn input(&self, pairing: Pairing) -> Option<&Datapoint> {
        self.point(Direction::Input, pairing)
    }

    /// Where the channel says how it is.
    #[must_use]
    pub fn output(&self, pairing: Pairing) -> Option<&Datapoint> {
        self.point(Direction::Output, pairing)
    }

    fn point(&self, direction: Direction, pairing: Pairing) -> Option<&Datapoint> {
        self.datapoints
            .iter()
            .find(|d| d.id.direction() == direction && d.pairing == Some(pairing))
    }

    /// The setting with this number, `0x15` for `par0015`.
    #[must_use]
    pub fn parameter(&self, number: u16) -> Option<&str> {
        self.parameters.get(&number).map(String::as_str)
    }
}

/// A device: a serial + its channels + a display name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub serial: DeviceSerial,
    pub display_name: Option<String>,
    /// The number of its floor, for [`SysAp::place`].
    pub floor: Option<String>,
    /// The number of its room, for [`SysAp::place`].
    pub room: Option<String>,
    /// The number of its model.
    pub model: Option<String>,
    /// The System Access Point does not reach it.
    pub is_unresponsive: bool,
    pub channels: Vec<Channel>,
}

/// A floor of the house.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Floor {
    pub name: String,
    /// The names of its rooms, by their numbers.
    pub rooms: BTreeMap<String, String>,
}

/// Where something is, by the names in the plan of the house.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Place<'a> {
    pub floor: Option<&'a str>,
    pub room: Option<&'a str>,
}

/// The whole installation as parsed from a get-all response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SysAp {
    pub id: String,
    /// What the household calls it.
    pub name: Option<String>,
    /// The floors, by their numbers.
    pub floors: BTreeMap<String, Floor>,
    /// In the order of their serials.
    pub devices: Vec<Device>,
}

impl SysAp {
    /// Parse a get-all configuration response.
    ///
    /// Channels whose `functionID` is not in the curated [`Function`] set are
    /// skipped (they are out of scope, not an error). Datapoints with
    /// an unrecognised pairing ID are kept with `pairing: None` so the raw id
    /// round-trips.
    ///
    /// # Errors
    /// Returns [`ParseError`] if the JSON is malformed or the top-level shape
    /// (a single sysAP object containing `devices`) is missing.
    pub fn parse_get_all(input: &str) -> Result<Self, ParseError> {
        let root: Json =
            serde_json::from_str(input).map_err(|e| ParseError::Malformed(e.to_string()))?;
        let top = root
            .as_object()
            .ok_or_else(|| ParseError::Shape("top level is not an object".into()))?;
        let (sysap_id, sysap) = top
            .iter()
            .next()
            .ok_or_else(|| ParseError::Shape("no sysAP entry".into()))?;
        let device_map = sysap["devices"]
            .as_object()
            .ok_or_else(|| ParseError::Shape("missing devices object".into()))?;
        let mut devices: Vec<Device> = device_map
            .iter()
            .filter_map(|(serial, fields)| device(serial, fields.as_object()?))
            .collect();
        devices.sort_by(|a, b| a.serial.as_str().cmp(b.serial.as_str()));
        Ok(Self {
            id: sysap_id.clone(),
            name: text(&sysap["sysapName"]),
            floors: entries(&sysap["floorplan"]["floors"])
                .filter_map(|(number, fields)| Some((number.clone(), floor(fields)?)))
                .collect(),
            devices,
        })
    }

    /// Total channel count across all devices.
    #[must_use]
    pub fn channel_count(&self) -> usize {
        self.devices.iter().map(|d| d.channels.len()).sum()
    }

    /// The names of the floor and the room with these numbers.
    #[must_use]
    pub fn place(&self, floor: Option<&str>, room: Option<&str>) -> Place<'_> {
        let Some(floor) = floor.and_then(|number| self.floors.get(number)) else {
            return Place::default();
        };
        Place {
            floor: Some(&floor.name),
            room: room
                .and_then(|number| floor.rooms.get(number))
                .map(String::as_str),
        }
    }

    /// The device with this serial.
    #[must_use]
    pub fn device(&self, serial: &DeviceSerial) -> Option<&Device> {
        let place = self.find(serial)?;
        self.devices.get(place)
    }

    /// Write down that a datapoint has the value `value` now. Returns the one
    /// it had, or `None` if there is no such datapoint.
    pub fn set_value(
        &mut self,
        serial: &DeviceSerial,
        channel: ChannelId,
        datapoint: DatapointId,
        value: &str,
    ) -> Option<Option<String>> {
        let place = self.find(serial)?;
        let channels = &mut self.devices.get_mut(place)?.channels;
        let channel = channels.iter_mut().find(|known| known.id == channel)?;
        let mut points = channel.datapoints.iter_mut();
        let point = points.find(|known| known.id == datapoint)?;
        Some(point.value.replace(value.to_owned()))
    }

    fn find(&self, serial: &DeviceSerial) -> Option<usize> {
        self.devices
            .binary_search_by(|device| device.serial.as_str().cmp(serial.as_str()))
            .ok()
    }
}

/// The names and values in `json`, none if it has none.
fn entries(json: &Json) -> impl Iterator<Item = (&String, &Json)> {
    json.as_object().into_iter().flatten()
}

/// The text of a string or a number that is not empty.
fn text(json: &Json) -> Option<String> {
    let text = match json {
        Json::String(text) => text.clone(),
        Json::Number(number) => number.to_string(),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

fn field(fields: &Map<String, Json>, name: &str) -> Option<String> {
    text(fields.get(name)?)
}

fn floor(fields: &Json) -> Option<Floor> {
    let rooms = entries(&fields["rooms"]);
    Some(Floor {
        name: text(&fields["name"])?,
        rooms: rooms
            .filter_map(|(number, fields)| Some((number.clone(), text(&fields["name"])?)))
            .collect(),
    })
}

fn device(serial: &str, fields: &Map<String, Json>) -> Option<Device> {
    let channels = fields.get("channels").into_iter().flat_map(entries);
    let mut channels: Vec<Channel> = channels
        .filter_map(|(id, fields)| channel(id, fields.as_object()?))
        .collect();
    channels.sort_by_key(|channel| channel.id);
    Some(Device {
        serial: DeviceSerial::parse(serial).ok()?,
        display_name: field(fields, "displayName"),
        floor: field(fields, "floor"),
        room: field(fields, "room"),
        model: field(fields, "deviceId"),
        is_unresponsive: fields.get("unresponsive") == Some(&Json::Bool(true)),
        channels,
    })
}

fn channel(id: &str, fields: &Map<String, Json>) -> Option<Channel> {
    let id = ChannelId::parse(id).ok()?;
    let function = field(fields, "functionID")?;
    let function = u16::from_str_radix(function.trim(), 16).ok()?;
    let parameters = fields.get("parameters").into_iter().flat_map(entries);
    let mut datapoints = Vec::new();
    for (group, direction) in [("inputs", Direction::Input), ("outputs", Direction::Output)] {
        let group = fields.get(group).into_iter().flat_map(entries);
        datapoints.extend(group.filter_map(|(id, fields)| datapoint(id, direction, fields)));
    }
    Some(Channel {
        id,
        function: Function::from_id(function)?,
        name: field(fields, "displayName"),
        room: field(fields, "room"),
        floor: field(fields, "floor"),
        datapoints,
        parameters: parameters
            .filter_map(|(id, value)| {
                let number = u16::from_str_radix(id.strip_prefix("par")?, 16).ok()?;
                Some((number, text(value)?))
            })
            .collect(),
    })
}

fn datapoint(id: &str, expected: Direction, fields: &Json) -> Option<Datapoint> {
    let id = DatapointId::parse(id).ok()?;
    // Trust the group it appeared under, but only keep ids whose own direction
    // prefix matches — guards against a mis-filed entry.
    if id.direction() != expected || !fields.is_object() {
        return None;
    }
    let number = text(&fields["pairingID"]);
    let raw_pairing_id = number
        .and_then(|number| number.trim().parse().ok())
        .unwrap_or(0);
    Some(Datapoint {
        id,
        pairing: Pairing::from_id(raw_pairing_id),
        raw_pairing_id,
        value: text(&fields["value"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const SAMPLE: &str = r#"
    {
      "00000000-0000-0000-0000-000000000000": {
        "devices": {
          "ABB700C12345": {
            "displayName": "Wohnzimmer Decke",
            "channels": {
              "ch0003": {
                "functionID": "0012",
                "room": "Wohnzimmer",
                "floor": "EG",
                "inputs": { "idp0000": { "pairingID": 1, "value": "0" },
                            "idp0002": { "pairingID": 17, "value": "50" } },
                "outputs": { "odp0000": { "pairingID": 256, "value": "1" } }
              },
              "ch0001": {
                "functionID": "0061",
                "room": "Wohnzimmer",
                "inputs": { "idp0000": { "pairingID": 32, "value": "0" } },
                "outputs": { "odp0001": { "pairingID": 289, "value": "75" } }
              },
              "ch00ff": {
                "functionID": "9999",
                "outputs": {}
              }
            }
          }
        }
      }
    }
    "#;

    #[test]
    fn parses_top_level_and_device() -> TestResult {
        let sysap = SysAp::parse_get_all(SAMPLE)?;
        assert_eq!(sysap.id, "00000000-0000-0000-0000-000000000000");
        assert_eq!(sysap.devices.len(), 1);
        let dev = &sysap.devices[0];
        assert_eq!(dev.serial.as_str(), "ABB700C12345");
        assert_eq!(dev.display_name.as_deref(), Some("Wohnzimmer Decke"));
        Ok(())
    }

    #[test]
    fn skips_unknown_function_channel() -> TestResult {
        let sysap = SysAp::parse_get_all(SAMPLE)?;
        // ch00ff has functionID 9999 (not curated) and is dropped.
        assert_eq!(sysap.channel_count(), 2);
        Ok(())
    }

    #[test]
    fn channel_function_and_room_decoded() -> TestResult {
        let sysap = SysAp::parse_get_all(SAMPLE)?;
        let dev = &sysap.devices[0];
        let dimmer = dev
            .channels
            .iter()
            .find(|c| c.id() == ChannelId::new(3))
            .ok_or("ch0003 present")?;
        assert_eq!(dimmer.function(), Function::DimmingActuator);
        assert_eq!(dimmer.room(), Some("Wohnzimmer"));
        assert_eq!(dimmer.floor(), Some("EG"));
        Ok(())
    }

    #[test]
    fn datapoints_split_input_output_and_map_pairing() -> TestResult {
        let sysap = SysAp::parse_get_all(SAMPLE)?;
        let dev = &sysap.devices[0];
        let dimmer = dev
            .channels
            .iter()
            .find(|c| c.id() == ChannelId::new(3))
            .ok_or("ch0003")?;
        // Switch-on input present, mapped to a pairing.
        let on = dimmer
            .datapoint_for(Pairing::SwitchOnOff)
            .ok_or("switch on/off input")?;
        assert!(on.id.is_input());
        assert_eq!(on.value.as_deref(), Some("0"));
        // Brightness setpoint (pairingID 17 = 0x11).
        let bri = dimmer
            .datapoint_for(Pairing::SetBrightness)
            .ok_or("brightness input")?;
        assert_eq!(bri.value.as_deref(), Some("50"));
        // Reported on/off output (pairingID 256 = 0x100).
        let info = dimmer
            .datapoint_for(Pairing::InfoOnOff)
            .ok_or("info output")?;
        assert_eq!(info.id.direction(), Direction::Output);
        assert_eq!(info.value.as_deref(), Some("1"));
        Ok(())
    }

    #[test]
    fn blind_channel_position_output() -> TestResult {
        let sysap = SysAp::parse_get_all(SAMPLE)?;
        let blind = sysap.devices[0]
            .channels
            .iter()
            .find(|c| c.function() == Function::BlindActuator)
            .ok_or("blind channel")?;
        let pos = blind
            .datapoint_for(Pairing::InfoBlindPosition)
            .ok_or("position output")?;
        assert_eq!(pos.value.as_deref(), Some("75"));
        Ok(())
    }

    #[test]
    fn unknown_pairing_id_kept_as_raw() -> TestResult {
        let json = r#"
        {"sid":{"devices":{"ABB700C12345":{"channels":{"ch0000":{
            "functionID":"0007",
            "outputs":{"odp0009":{"pairingID":40000,"value":"x"}}
        }}}}}}"#;
        let sysap = SysAp::parse_get_all(json)?;
        let dp = &sysap.devices[0].channels[0].datapoints()[0];
        assert_eq!(dp.pairing, None);
        assert_eq!(dp.raw_pairing_id, 40000);
        assert_eq!(dp.id.to_string(), "odp0009");
        Ok(())
    }

    #[test]
    fn rejects_malformed_json() {
        assert!(matches!(
            SysAp::parse_get_all("{not json"),
            Err(ParseError::Malformed(_))
        ));
    }

    #[test]
    fn rejects_missing_devices() {
        assert!(matches!(
            SysAp::parse_get_all(r#"{"sid":{}}"#),
            Err(ParseError::Shape(_))
        ));
    }
}
