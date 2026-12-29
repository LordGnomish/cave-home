// SPDX-License-Identifier: Apache-2.0
//! The valves of a heating and a cooling, and how good the air is.

use crate::house::{BATH, BEDROOM, KITCHEN, UUID, channel, device, house, serial};
use crate::point::AccessPoint;
use crate::support::{House, TestResult, quick};
use serde_json::{Value, json};

/// The usual house with a unit for heating and cooling, and a sensor for the air.
async fn with_valves() -> Result<House, crate::support::TestError> {
    let mut known = house();
    let heat = [(48, "0")];
    let cool = [(50, "0")];
    let both = [(48, "0"), (50, "0")];
    let unit = vec![
        channel("0027", "Bath floor", BATH, &heat, &[(305, "35")]),
        channel(
            "00e8",
            "Bedroom ceiling water",
            BEDROOM,
            &cool,
            &[(306, "0")],
        ),
        channel(
            "0029",
            "Kitchen floor",
            KITCHEN,
            &both,
            &[(305, "?"), (306, "100")],
        ),
    ];
    let air = [
        (1563, "812.5"),
        (1576, "0"),
        (1570, "104"),
        (1577, "1"),
        (337, "47"),
    ];
    let devices = &mut known[UUID]["devices"];
    devices[serial(41)] = device("Heating unit", unit);
    devices[serial(42)] = device("Air", vec![channel("00bd", "Bedroom", BEDROOM, &[], &air)]);
    House::with(AccessPoint::with(known).await?, quick()).await
}

#[tokio::test]
async fn a_valve_says_how_far_it_is_open_and_is_set() -> TestResult {
    let house = with_valves().await?;
    let names = [
        "device_class",
        "current_position",
        "is_closed",
        "supported_features",
    ];
    for (id, state, position) in [
        ("valve.bath_floor", "open", json!(35)),
        ("valve.bedroom_ceiling_water", "closed", json!(0)),
        ("valve.kitchen_floor_heating", "unknown", Value::Null),
        ("valve.kitchen_floor_cooling", "open", json!(100)),
    ] {
        assert_eq!(house.state(id), state, "{id}");
        let expected = json!({
            "device_class": "water", "current_position": position,
            "is_closed": position.as_u64().map(|position| position == 0), "supported_features": 7,
        });
        assert_eq!(house.attributes(id, &names), expected, "{id}");
    }
    assert_eq!(house.room("valve.bath_floor"), "Bath");
    let position = json!({ "position": 60 });
    for (service, id, data, name, written) in [
        (
            "valve.set_valve_position",
            "valve.bath_floor",
            position,
            "Bath floor",
            (48, "60"),
        ),
        (
            "valve.close_valve",
            "valve.bath_floor",
            Value::Null,
            "Bath floor",
            (48, "0"),
        ),
        (
            "valve.open_valve",
            "valve.bedroom_ceiling_water",
            Value::Null,
            "Bedroom ceiling water",
            (50, "100"),
        ),
        (
            "valve.close_valve",
            "valve.kitchen_floor_cooling",
            Value::Null,
            "Kitchen floor",
            (50, "0"),
        ),
        (
            "valve.open_valve",
            "valve.kitchen_floor_heating",
            Value::Null,
            "Kitchen floor",
            (48, "100"),
        ),
    ] {
        house.call(service, id, data).await?;
        let last = house.point.commands(name).pop();
        assert_eq!(last, Some((written.0, written.1.to_owned())), "{id}");
    }
    // The state is what the valve says.
    assert_eq!(house.state("valve.bedroom_ceiling_water"), "closed");
    house.point.says("Bedroom ceiling water", 306, "100")?;
    house
        .until_state("valve.bedroom_ceiling_water", "open")
        .await?;
    house.stop().await
}

#[tokio::test]
async fn the_air_has_five_sensors() -> TestResult {
    let house = with_valves().await?;
    let names = ["device_class", "unit_of_measurement", "state_class"];
    let measured = |class: Value, unit: Value| json!({ "device_class": class, "unit_of_measurement": unit, "state_class": "measurement" });
    for (id, state, attributes) in [
        (
            "sensor.bedroom_carbon_dioxide",
            "812.5",
            measured(json!("carbon_dioxide"), json!("ppm")),
        ),
        (
            "sensor.bedroom_air_quality",
            "104",
            measured(Value::Null, Value::Null),
        ),
        (
            "sensor.bedroom_humidity",
            "47",
            measured(json!("humidity"), json!("%")),
        ),
    ] {
        assert_eq!(house.state(id), state, "{id}");
        assert_eq!(house.attributes(id, &names), attributes, "{id}");
    }
    for (id, state) in [
        ("binary_sensor.bedroom_too_much_carbon_dioxide", "off"),
        ("binary_sensor.bedroom_bad_air", "on"),
    ] {
        assert_eq!(house.state(id), state, "{id}");
        assert_eq!(house.attribute(id, "device_class"), json!("gas"), "{id}");
        // Somebody opens a window, and nobody has to leave the house.
        assert_eq!(house.attribute(id, "danger"), json!(false), "{id}");
    }
    house.point.says("Bedroom", 1576, "1")?;
    house
        .until_state("binary_sensor.bedroom_too_much_carbon_dioxide", "on")
        .await?;
    house.stop().await
}
