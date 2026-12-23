// SPDX-License-Identifier: Apache-2.0
//! The whole configuration as the System Access Point sends it: devices say
//! which floor and room they are in by number, and the names are in the plan
//! of the house (<https://developer.eu.mybuildings.abb.com/fah_local/concepts>).

use cave_home_free_home::{ChannelId, Device, Function, ParseError, SysAp};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const HOUSE: &str = r#"{
  "00000000-0000-0000-0000-000000000000": {
    "sysapName": "Example house",
    "floorplan": { "floors": {
      "01": { "name": "Ground floor", "rooms": { "01": { "name": "Kitchen" }, "02": { "name": "Hall" } } },
      "02": { "name": "Upstairs", "rooms": { "01": { "name": "Bedroom" } } },
      "03": { "name": "Attic", "rooms": null }
    } },
    "devices": {
      "ABB7F5000001": {
        "displayName": "Four switches", "floor": "01", "room": "02",
        "unresponsive": false, "deviceId": "900A",
        "channels": {
          "ch0000": { "displayName": "Table 🍽", "functionID": "0007", "floor": "01", "room": "01",
            "inputs":  { "idp0000": { "pairingID": 1, "value": "0" } },
            "outputs": { "odp0000": { "pairingID": 256, "value": "1" }, "odp0001": { "pairingID": 257 } },
            "parameters": { "par0015": "60" } },
          "ch0001": { "displayName": null, "functionID": "0007", "floor": "02", "room": "01" },
          "ch0002": { "functionID": "0007" },
          "ch0003": { "functionID": "0007", "floor": "03" },
          "ch0004": { "functionID": "0007", "floor": "09", "room": "09" },
          "ch0005": { "functionID": "7777", "floor": "01", "room": "01" },
          "ch0006": "nonsense"
        }
      },
      "ABB7F5000002": { "displayName": "Sleeping", "unresponsive": true },
      "ABB7F5000003": null
    },
    "users": {}
  }
}"#;

fn device<'a>(house: &'a SysAp, serial: &str) -> Result<&'a Device, String> {
    let mut devices = house.devices.iter();
    devices
        .find(|device| device.serial.as_str() == serial)
        .ok_or_else(|| format!("no {serial}"))
}

#[test]
fn rooms_and_floors_have_the_names_of_the_plan() -> TestResult {
    let house = SysAp::parse_get_all(HOUSE)?;
    assert_eq!(house.name.as_deref(), Some("Example house"));
    let switches = device(&house, "ABB7F5000001")?;
    let places: Vec<_> = switches
        .channels
        .iter()
        .map(|channel| house.place(channel.floor(), channel.room()))
        .map(|place| (place.floor, place.room))
        .collect();
    assert_eq!(
        places,
        [
            (Some("Ground floor"), Some("Kitchen")),
            (Some("Upstairs"), Some("Bedroom")),
            (None, None),
            (Some("Attic"), None),
            (None, None),
        ]
    );
    let hall = house.place(switches.floor.as_deref(), switches.room.as_deref());
    assert_eq!(hall.room, Some("Hall"));
    Ok(())
}

#[test]
fn a_channel_has_a_name_and_settings_of_its_own() -> TestResult {
    let house = SysAp::parse_get_all(HOUSE)?;
    let [table, second, ..] = &device(&house, "ABB7F5000001")?.channels[..] else {
        return Err("fewer than two channels".into());
    };
    assert_eq!(table.id(), ChannelId::new(0));
    assert_eq!(table.name(), Some("Table 🍽"));
    assert_eq!(table.parameter(0x15), Some("60"));
    assert_eq!(table.parameter(0x16), None);
    assert_eq!(second.name(), None);
    assert_eq!(second.function(), Function::SwitchActuator);
    Ok(())
}

#[test]
fn letters_outside_of_the_first_plane_can_be_written_as_escapes() -> TestResult {
    let text = HOUSE.replace("🍽", "\\ud83c\\udf7d");
    let house = SysAp::parse_get_all(&text)?;
    let table = device(&house, "ABB7F5000001")?.channels.first();
    assert_eq!(table.and_then(|table| table.name()), Some("Table 🍽"));
    Ok(())
}

#[test]
fn a_device_says_whether_it_answers() -> TestResult {
    let house = SysAp::parse_get_all(HOUSE)?;
    assert!(!device(&house, "ABB7F5000001")?.is_unresponsive);
    let sleeping = device(&house, "ABB7F5000002")?;
    assert!(sleeping.is_unresponsive);
    assert_eq!(sleeping.channels.len(), 0);
    // A device that is no device is left out, and the others are not.
    assert_eq!(house.devices.len(), 2);
    assert_eq!(
        device(&house, "ABB7F5000001")?.model.as_deref(),
        Some("900A")
    );
    Ok(())
}

#[test]
fn inputs_and_outputs_with_one_meaning_are_told_apart() -> TestResult {
    use cave_home_free_home::Pairing::{InfoOnOff, SwitchOnOff};
    let house = SysAp::parse_get_all(HOUSE)?;
    let table = device(&house, "ABB7F5000001")?.channels.first();
    let table = table.ok_or("no channel")?;
    let id =
        |point: Option<&cave_home_free_home::Datapoint>| point.map(|point| point.id.to_string());
    assert_eq!(id(table.input(SwitchOnOff)).as_deref(), Some("idp0000"));
    assert_eq!(id(table.output(SwitchOnOff)), None);
    assert_eq!(id(table.output(InfoOnOff)).as_deref(), Some("odp0000"));
    assert_eq!(id(table.input(InfoOnOff)), None);
    Ok(())
}

#[test]
fn a_new_value_goes_to_its_datapoint() -> TestResult {
    let mut house = SysAp::parse_get_all(HOUSE)?;
    let serial = device(&house, "ABB7F5000001")?.serial.clone();
    let point = "odp0000".parse_point()?;
    let channel = ChannelId::new(0);
    assert_eq!(
        house.set_value(&serial, channel, point, "0"),
        Some(Some("1".to_owned()))
    );
    assert_eq!(
        house.set_value(&serial, channel, point, "0"),
        Some(Some("0".to_owned()))
    );
    assert_eq!(
        house.set_value(&serial, ChannelId::new(9), point, "0"),
        None
    );
    let table = device(&house, "ABB7F5000001")?.channels.first();
    let value = table.and_then(|table| table.output(cave_home_free_home::Pairing::InfoOnOff));
    assert_eq!(value.and_then(|point| point.value.as_deref()), Some("0"));
    Ok(())
}

trait ParsePoint {
    fn parse_point(&self)
    -> Result<cave_home_free_home::DatapointId, cave_home_free_home::IdError>;
}

impl ParsePoint for str {
    fn parse_point(
        &self,
    ) -> Result<cave_home_free_home::DatapointId, cave_home_free_home::IdError> {
        cave_home_free_home::DatapointId::parse(self)
    }
}

#[test]
fn a_large_house_is_read_in_a_moment() -> TestResult {
    let mut devices = String::new();
    for number in 0..4000 {
        let name = "Lamp ".repeat(40);
        write!(
            devices,
            r#""ABB7F6{number:06}": {{ "displayName": "{name}", "channels": {{ "ch0000": {{
                "functionID": "0007", "displayName": "{name}" }} }} }},"#
        )?;
    }
    let text = format!(r#"{{ "x": {{ "devices": {{ {devices} "ABB7F5000001": {{}} }} }} }}"#);
    assert!(text.len() > 1_500_000);
    let started = Instant::now();
    let house = SysAp::parse_get_all(&text)?;
    assert_eq!(house.devices.len(), 4001);
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    Ok(())
}

#[test]
fn what_is_nested_without_an_end_is_refused() {
    let text = format!("{}1{}", "[".repeat(100_000), "]".repeat(100_000));
    assert!(matches!(
        SysAp::parse_get_all(&text),
        Err(ParseError::Malformed(_))
    ));
}
