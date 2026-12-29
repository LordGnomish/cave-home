// SPDX-License-Identifier: Apache-2.0
//! What an `OpenGarage` says, and what it is in the home.

use super::line::Order;
use crate::DeviceClass;
use crate::shown::{Thing, UNKNOWN, attributes};
use cave_home_core::DeviceInfo;
use cave_home_hub::Control;
use cave_home_hub::feature::cover::{CLOSE, OPEN};
use serde_json::{Value, json};
use std::sync::Arc;

/// The name of these devices in the home, as in Home Assistant.
pub const PLATFORM: &str = "opengarage";

/// Where the door is, as the device says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Door {
    Closed,
    Open,
    /// It stands still somewhere in between.
    Between,
    Closing,
    Opening,
    Unknown,
}

/// What the device says of the way in front of the door. A device with the
/// sensor has three answers, and one that has no sensor is a fourth case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The device has no sensor for it, and says nothing of it.
    NoSensor,
    /// The way is clear.
    Clear,
    /// Something is in the way of the door.
    Blocked,
    /// Nobody knows: `obstruct_valid` is anything but missing or 1, or there
    /// is no value (`null`), or the value is neither 0 nor 1.
    Unknown,
}

/// What the device says of itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Said {
    pub mac: String,
    pub name: Option<String>,
    pub door: Door,
    /// What it says of the way in front of the door.
    pub way: Way,
    /// Whether it can tell the door which way to go. With the usual two wires
    /// it only turns the door on, off and round.
    pub knows_ways: bool,
    /// Whether it takes an order in the body of a question, as it does from
    /// 1.2.7 on.
    pub takes_bodies: bool,
    /// Whether there is a car, `None` if it cannot tell.
    car: Option<bool>,
    has_car_sensor: bool,
    version: Option<String>,
    measured: Vec<(&'static Sensor, Option<f64>)>,
}

#[derive(Debug, PartialEq, Eq)]
struct Sensor {
    key: &'static str,
    name: &'static str,
    class: &'static str,
    unit: &'static str,
}

/// As in `sensor.py` of Home Assistant.
const SENSORS: [Sensor; 4] = [
    Sensor {
        key: "dist",
        name: "Distance",
        class: "distance",
        unit: "cm",
    },
    Sensor {
        key: "rssi",
        name: "Signal strength",
        class: "signal_strength",
        unit: "dBm",
    },
    Sensor {
        key: "temp",
        name: "Temperature",
        class: "temperature",
        unit: "°C",
    },
    Sensor {
        key: "humid",
        name: "Humidity",
        class: "humidity",
        unit: "%",
    },
];

impl Said {
    /// `None` if this is no `OpenGarage`.
    pub fn read(said: &Value) -> Option<Self> {
        let door = said.get("door")?;
        let mac = said["mac"].as_str()?.trim().to_lowercase();
        if mac.is_empty()
            || !mac
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b':')
        {
            return None;
        }
        let number = |name: &str| said[name].as_i64();
        // The door is fresh until the device says 0 that it has gone stale.
        let door_is_fresh = number("door_valid") != Some(0);
        let valid = said.get("obstruct_valid");
        // The way in front of the door counts only when `obstruct_valid` is
        // missing or exactly 1. Anything else — 2, 0, `false`, `null`, a text
        // — and nobody knows whether the way is clear.
        let way_counts = valid.is_none_or(|value| value.as_i64() == Some(1));
        let name = said["name"].as_str().map(str::trim);
        let version = number("fwv").map(|number| {
            // 127 is 1.2.7.
            let digits: Vec<String> = number.to_string().chars().map(String::from).collect();
            digits.join(".")
        });
        let there = SENSORS
            .iter()
            .filter(|sensor| said.get(sensor.key).is_some());
        Some(Self {
            mac,
            name: name.filter(|name| !name.is_empty()).map(str::to_owned),
            door: match door.as_i64() {
                _ if !door_is_fresh => Door::Unknown,
                Some(0) => Door::Closed,
                Some(1) => Door::Open,
                Some(2) => Door::Between,
                Some(3) => Door::Closing,
                Some(4) => Door::Opening,
                _ => Door::Unknown,
            },
            way: match said.get("obstruct") {
                // A device without the sensor says nothing of the way.
                None => Way::NoSensor,
                // A sensor that says `null` is not "no sensor": nobody knows.
                Some(Value::Null) => Way::Unknown,
                Some(_) => match (way_counts, number("obstruct")) {
                    (true, Some(0)) => Way::Clear,
                    (true, Some(1)) => Way::Blocked,
                    // The value does not count, or is neither 0 nor 1.
                    _ => Way::Unknown,
                },
            },
            knows_ways: number("secv") == Some(2),
            takes_bodies: number("fwv").is_some_and(|number| number >= 127),
            car: match number("vehicle") {
                Some(0) => Some(false),
                Some(1) => Some(true),
                _ => None,
            },
            // 3 is a device that is not made for it.
            has_car_sensor: number("vehicle").is_some_and(|number| number != 3),
            version,
            measured: there
                .map(|sensor| (sensor, crate::somfy::number(&said[sensor.key])))
                .collect(),
        })
    }
}

/// Everything the device is in the home. `goes` is where the door is on its way
/// to because of the home, and `problem` why it has not arrived.
pub fn things(
    said: &Said,
    name: Option<&str>,
    goes: Option<Order>,
    problem: Option<&str>,
    control: &Arc<dyn Control>,
) -> Vec<Thing> {
    let name = name.or(said.name.as_deref()).unwrap_or("Garage door");
    let device = DeviceInfo {
        identifiers: vec![(PLATFORM.to_owned(), said.mac.clone())],
        connections: vec![("mac".to_owned(), said.mac.clone())],
        manufacturer: Some("Open Garage".to_owned()),
        name: Some(name.to_owned()),
        sw_version: said.version.clone(),
        suggested_area: Some("Garage".to_owned()),
        ..DeviceInfo::default()
    };
    let thing = |domain, key: &str, what: &str, state: Option<&str>, shown: Value| Thing {
        domain,
        unique_id: if key.is_empty() {
            said.mac.clone()
        } else {
            format!("{}_{key}", said.mac)
        },
        name: if what.is_empty() {
            name.to_owned()
        } else {
            format!("{name} {what}")
        },
        device: device.clone(),
        state: state.map(str::to_owned),
        attributes: attributes(shown),
        control: None,
    };
    let is_closed = match said.door {
        Door::Unknown => None,
        door => Some(door == Door::Closed),
    };
    let state = match (said.door, goes) {
        (Door::Opening, _) | (Door::Closed | Door::Between, Some(Order::Open)) => "opening",
        (Door::Closing, _) | (Door::Open | Door::Between, Some(Order::Close)) => "closing",
        (Door::Closed, _) => "closed",
        (Door::Open | Door::Between, _) => "open",
        (Door::Unknown, _) => UNKNOWN,
    };
    let door = json!({
        "device_class": DeviceClass::Garage.word(),
        "supported_features": OPEN | CLOSE,
        "is_closed": is_closed,
        "current_position": match state {
            "closed" => Some(0),
            "open" if said.door == Door::Open => Some(100),
            _ => None,
        },
    });
    let on = |is_so: bool| Some(if is_so { "on" } else { "off" });
    let mut things = vec![
        Thing {
            control: Some(control.clone()),
            ..thing("cover", "", "", Some(state), door)
        },
        thing(
            "binary_sensor",
            "problem",
            "Problem",
            on(problem.is_some()),
            json!({ "device_class": "problem", "reason": problem }),
        ),
    ];
    if said.has_car_sensor {
        let car = said.car.and_then(on);
        things.push(thing("binary_sensor", "vehicle", "Vehicle", car, json!({})));
    }
    for (sensor, value) in &said.measured {
        let value = value.map_or_else(|| UNKNOWN.to_owned(), |value| value.to_string());
        let shown = json!({
            "device_class": sensor.class,
            "unit_of_measurement": sensor.unit,
            "state_class": "measurement",
        });
        things.push(thing(
            "sensor",
            sensor.key,
            sensor.name,
            Some(&value),
            shown,
        ));
    }
    things
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_door_is_where_the_device_says_and_unknown_otherwise() -> TestResult {
        for (fields, expected) in [
            (json!({ "door": 0 }), Door::Closed),
            (json!({ "door": 1 }), Door::Open),
            (json!({ "door": 2 }), Door::Between),
            (json!({ "door": 3 }), Door::Closing),
            (json!({ "door": 4 }), Door::Opening),
            (json!({ "door": 5 }), Door::Unknown),
            (json!({ "door": 77 }), Door::Unknown),
            (json!({ "door": "shut" }), Door::Unknown),
            // It has not heard from the door for too long.
            (json!({ "door": 0, "door_valid": 0 }), Door::Unknown),
        ] {
            let mut said = fields.clone();
            said["mac"] = json!("00:00:5E:00:53:01");
            let said = Said::read(&said).ok_or("no device")?;
            assert_eq!(said.door, expected, "{fields}");
            assert_eq!(said.mac, "00:00:5e:00:53:01");
        }
        Ok(())
    }

    #[test]
    fn something_else_is_no_garage() {
        for said in [
            json!({}),
            json!({ "door": 1 }),
            json!({ "mac": "00:00:5E:00:53:01" }),
            json!({ "door": 1, "mac": "../x" }),
            json!([]),
        ] {
            assert_eq!(Said::read(&said), None, "{said}");
        }
    }

    #[test]
    fn the_way_in_front_of_the_door_is_one_of_four_things() -> TestResult {
        let way_of = |fields: Value| -> Result<Way, Box<dyn std::error::Error>> {
            let mut said = fields;
            said["mac"] = json!("00:00:5E:00:53:01");
            said["door"] = json!(0);
            let said = Said::read(&said).ok_or("no device")?;
            Ok(said.way)
        };
        // No sensor at all.
        assert_eq!(way_of(json!({}))?, Way::NoSensor);
        assert_eq!(way_of(json!({ "obstruct_valid": 1 }))?, Way::NoSensor);
        // A value that counts.
        assert_eq!(
            way_of(json!({ "obstruct": 0, "obstruct_valid": 1 }))?,
            Way::Clear
        );
        assert_eq!(
            way_of(json!({ "obstruct": 1, "obstruct_valid": 1 }))?,
            Way::Blocked
        );
        // Without `obstruct_valid` the value counts as well.
        assert_eq!(way_of(json!({ "obstruct": 0 }))?, Way::Clear);
        assert_eq!(way_of(json!({ "obstruct": 1 }))?, Way::Blocked);
        // The value does not count.
        assert_eq!(
            way_of(json!({ "obstruct": 0, "obstruct_valid": 0 }))?,
            Way::Unknown
        );
        assert_eq!(
            way_of(json!({ "obstruct": 1, "obstruct_valid": 0 }))?,
            Way::Unknown
        );
        // `obstruct_valid` counts only when it is missing or exactly 1:
        // anything else, and nobody knows.
        assert_eq!(
            way_of(json!({ "obstruct": 0, "obstruct_valid": 2 }))?,
            Way::Unknown
        );
        assert_eq!(
            way_of(json!({ "obstruct": 1, "obstruct_valid": 2 }))?,
            Way::Unknown
        );
        assert_eq!(
            way_of(json!({ "obstruct": 0, "obstruct_valid": false }))?,
            Way::Unknown
        );
        assert_eq!(
            way_of(json!({ "obstruct": 1, "obstruct_valid": false }))?,
            Way::Unknown
        );
        assert_eq!(
            way_of(json!({ "obstruct": 0, "obstruct_valid": null }))?,
            Way::Unknown
        );
        assert_eq!(
            way_of(json!({ "obstruct": 1, "obstruct_valid": null }))?,
            Way::Unknown
        );
        assert_eq!(
            way_of(json!({ "obstruct": 0, "obstruct_valid": "yes" }))?,
            Way::Unknown
        );
        assert_eq!(
            way_of(json!({ "obstruct": 1, "obstruct_valid": "yes" }))?,
            Way::Unknown
        );
        // A value that is neither 0 nor 1.
        assert_eq!(
            way_of(json!({ "obstruct": 7, "obstruct_valid": 1 }))?,
            Way::Unknown
        );
        assert_eq!(way_of(json!({ "obstruct": 7 }))?, Way::Unknown);
        assert_eq!(
            way_of(json!({ "obstruct": "shut", "obstruct_valid": 1 }))?,
            Way::Unknown
        );
        // `obstruct` that holds `null` is a sensor that says nothing, not
        // "no sensor": nobody knows.
        assert_eq!(way_of(json!({ "obstruct": null }))?, Way::Unknown);
        assert_eq!(
            way_of(json!({ "obstruct": null, "obstruct_valid": 1 }))?,
            Way::Unknown
        );
        Ok(())
    }
}
