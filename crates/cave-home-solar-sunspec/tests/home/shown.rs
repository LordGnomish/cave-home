// SPDX-License-Identifier: Apache-2.0
//! What the home has of the devices of a roof.

use crate::device::Device;
use crate::roof::{
    BASE, Chain, NOON, RUNNING, home, inverter, long, look_after, meter, place, roof,
};
use cave_home_energy::Lang;
use cave_home_energy::testing::{TestResult, within};
use cave_home_solar_sunspec::home::{SunSpec, SunSpecConfig};
use serde_json::json;

#[tokio::test]
async fn an_inverter_and_its_meter() -> TestResult {
    let device = Device::plug_in().await?;
    device.put(
        1,
        BASE,
        &roof(7500, 1_234_567, RUNNING, [-2500, 8000, 9_000_000]),
    );
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_they_are(&[
        ("sensor.roof_8_ac_power", "7500"),
        ("sensor.roof_8_ac_current", "32.6"),
        ("sensor.roof_8_ac_voltage", "230.1"),
        ("sensor.roof_8_frequency", "50.01"),
        ("sensor.roof_8_total_energy", "1234.567"),
        ("sensor.roof_8_temperature", "41.5"),
        ("sensor.roof_8_status", "running"),
        ("binary_sensor.roof_8_problem", "off"),
        ("sensor.meter_power", "-2500"),
        ("sensor.meter_energy_consumed", "8"),
        ("sensor.meter_energy_produced", "9000"),
    ])
    .await?;
    // It has never said what comes from the panels.
    assert_eq!(home.state("sensor.roof_8_dc_power"), None);
    let energy = |name| home.attribute("sensor.roof_8_total_energy", name);
    assert_eq!(energy("device_class"), json!("energy"));
    assert_eq!(energy("state_class"), json!("total_increasing"));
    assert_eq!(energy("unit_of_measurement"), json!("kWh"));
    assert_eq!(energy("friendly_name"), json!("Roof 8 Total energy"));
    let power = |name| home.attribute("sensor.roof_8_ac_power", name);
    assert_eq!(power("device_class"), json!("power"));
    assert_eq!(power("state_class"), json!("measurement"));
    assert_eq!(power("unit_of_measurement"), json!("W"));

    let devices = home.home.devices().list();
    let roof = devices
        .iter()
        .find(|device| device.name.as_deref() == Some("Roof 8"))
        .ok_or("no device")?;
    assert_eq!(roof.manufacturer.as_deref(), Some("Sunmaker"));
    assert_eq!(roof.model.as_deref(), Some("Roof 8"));
    assert_eq!(roof.serial_number.as_deref(), Some("R-1000"));
    assert_eq!(roof.sw_version.as_deref(), Some("1.2.3"));
    assert_eq!(devices.len(), 2);
    let entity = home.home.entities().get("sensor.roof_8_ac_power");
    let unique_id = entity.map(|entity| entity.unique_id);
    assert_eq!(unique_id.as_deref(), Some("Sunmaker_R-1000_power"));

    assert_eq!(device.connections(), (1, 1));
    adapter.stop().await;
    // It has ended when that returns.
    assert_eq!(
        home.state("sensor.roof_8_ac_power").as_deref(),
        Some("unavailable")
    );
    home.stop().await
}

/// The inverter is 1, and its meter has a number of its own.
#[tokio::test]
async fn two_units_behind_one_address_share_the_connection() -> TestResult {
    let device = Device::plug_in().await?;
    let of_roof = Chain::new()
        .who("Sunmaker", "Roof", "1")
        .model(103, &inverter(2000, 1000, RUNNING))
        .end();
    let of_meter = Chain::new()
        .who("Sunmaker", "Meter", "2")
        .model(203, &meter(500, 1000, 2000))
        .end();
    device.put(1, BASE, &of_roof);
    device.put(240, BASE, &of_meter);
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1, 240])?])?;
    home.until_they_are(&[
        ("sensor.roof_ac_power", "2000"),
        ("sensor.meter_power", "500"),
    ])
    .await?;
    device.is_asked(20).await?;
    assert_eq!(device.connections(), (1, 1));
    adapter.stop().await;
    home.stop().await
}

/// One box for the panels and the battery, in German.
#[tokio::test]
async fn a_battery_and_the_strings_of_a_roof() -> TestResult {
    let mut strings = vec![0; 48];
    strings[6] = 2;
    for (at, name, power) in [(8, 0x4F73, 1800), (28, 0x5765, 1200)] {
        strings[at + 1] = name;
        strings[at + 2] = 0x7400;
        strings[at + 11] = power;
        strings[at + 12..at + 14].copy_from_slice(&long(5000));
    }
    let mut battery = vec![0xFFFF; 62];
    battery[9] = 640;
    battery[14] = 4;
    battery[20] = 3;
    battery[45] = 1500;
    battery[54] = 0xFFFF;
    battery[61] = 0;
    let mut broken = inverter(1500, 1000, 7);
    broken[39] = 1 << 7;
    let device = Device::plug_in().await?;
    // The newer model says the same once more.
    let chain = Chain::new()
        .who("Sunmaker", "Hybrid", "H-1")
        .model(103, &broken)
        .model(120, &[0; 26])
        .model(160, &strings)
        .model(124, &[0xFFFF; 24])
        .model(802, &battery)
        .model(701, &[0xFFFF; 153])
        .end();
    device.put(1, BASE, &chain);
    let home = home()?;
    let config = SunSpecConfig {
        places: vec![place(&device, &[1])?],
        language: Lang::De,
        site: None,
    };
    let adapter = SunSpec::start(config, &home.home)?;
    home.until_they_are(&[
        ("sensor.hybrid_leistung", "1500"),
        ("sensor.hybrid_status", "fault"),
        ("binary_sensor.hybrid_problem", "on"),
        ("sensor.hybrid_strang_ost_leistung", "1800"),
        ("sensor.hybrid_strang_wet_leistung", "1200"),
        ("sensor.hybrid_strang_ost_energie", "5"),
        ("sensor.hybrid_ladestand", "64"),
        ("sensor.hybrid_batterieleistung", "-1500"),
        ("sensor.hybrid_batteriestatus", "charging"),
        ("binary_sensor.hybrid_batterieproblem", "off"),
    ])
    .await?;
    let problems = home.attribute("binary_sensor.hybrid_problem", "problems");
    assert_eq!(problems, json!(["over_temperature"]));
    let options = home.attribute("sensor.hybrid_batteriestatus", "options");
    assert_eq!(options.as_array().map(Vec::len), Some(7));
    let charge = home.attribute("sensor.hybrid_ladestand", "device_class");
    assert_eq!(charge, json!("battery"));
    adapter.stop().await;
    home.stop().await
}

/// It has a fault, or says what is wrong, or both.
#[tokio::test]
async fn an_inverter_with_a_problem() -> TestResult {
    let device = Device::plug_in().await?;
    let home = home()?;
    let problem = "binary_sensor.roof_problem";
    let shows = |state, events| {
        let mut says = inverter(100, 1000, state);
        says[39] = events;
        let chain = Chain::new().who("Sunmaker", "Roof", "1");
        device.put(1, BASE, &chain.model(103, &says).end());
    };
    shows(RUNNING, 0);
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is(problem, "off").await?;
    shows(7, 0);
    home.until_it_is(problem, "on").await?;
    shows(RUNNING, 0);
    home.until_it_is(problem, "off").await?;
    shows(RUNNING, 1);
    home.until_it_is(problem, "on").await?;
    let problems = home.attribute(problem, "problems");
    assert_eq!(problems, json!(["ground_fault"]));
    adapter.stop().await;
    home.stop().await
}

/// The registers begin at one of three addresses.
#[tokio::test]
async fn a_device_is_found_where_it_begins() -> TestResult {
    let [first, second] = [Device::plug_in().await?, Device::plug_in().await?];
    let chain = |name| {
        Chain::new()
            .who("Sunmaker", name, name)
            .model(111, &{
                let mut values = vec![0; 60];
                values[20..22].copy_from_slice(&long(2500.5_f32.to_bits()));
                values[46] = RUNNING;
                values
            })
            .end()
    };
    first.put(1, 0, &chain("Zero 1"));
    // Something else is at the first place, and it is not that.
    second.put(1, BASE, &[7, 7]);
    second.put(1, 50_000, &chain("Fifty 2"));
    let home = home()?;
    let places = vec![place(&first, &[1])?, place(&second, &[1])?];
    let adapter = look_after(&home, places)?;
    home.until_they_are(&[
        ("sensor.zero_1_ac_power", "2500.5"),
        ("sensor.fifty_2_ac_power", "2500.5"),
    ])
    .await?;
    adapter.stop().await;
    home.stop().await
}

/// Names, rooms and rules go by the ids, so they are the same ones after a
/// restart, and after the inverter has got another address.
#[tokio::test]
async fn the_ids_stay_after_a_restart() -> TestResult {
    let device = Device::plug_in().await?;
    device.put(1, BASE, &roof(100, 1000, RUNNING, [0, 1, 1]));
    let mut home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is("sensor.roof_8_ac_power", "100").await?;
    let entities = home.home.entities();
    entities.rename("sensor.roof_8_ac_power", Some("The sun"))?;
    adapter.stop().await;
    home = home.restart().await?;
    let moved = Device::plug_in().await?;
    moved.put(1, BASE, &roof(200, 1000, RUNNING, [0, 1, 1]));
    let adapter = look_after(&home, vec![place(&moved, &[1])?])?;
    home.until_it_is("sensor.roof_8_ac_power", "200").await?;
    let name = home.attribute("sensor.roof_8_ac_power", "friendly_name");
    assert_eq!(name, json!("The sun"));
    assert!(home.home.clock().now() >= NOON);
    adapter.stop().await;
    home.stop().await
}

/// The model for the strings, each with its power in W and its energy in Wh.
fn modules(each: &[(u16, u32)]) -> Vec<u16> {
    let mut values = vec![0; 8 + 20 * each.len()];
    values[6] = u16::try_from(each.len()).unwrap_or(0);
    for (module, (power, energy)) in values[8..].chunks_exact_mut(20).zip(each) {
        module[11] = *power;
        module[12..14].copy_from_slice(&long(*energy));
    }
    values
}

/// An inverter of Fronius with a battery tells of it as if it were two more
/// strings: what goes into it, and then what comes out.
#[tokio::test]
async fn the_battery_among_the_strings_of_a_fronius() -> TestResult {
    let mut storage = vec![0xFFFF; 24];
    storage[6] = 55;
    storage[9] = 3;
    storage[20] = 0;
    let sun = [(1500, 90_000), (500, 30_000)];
    let with_battery = |charging, discharging| {
        let battery = [(charging, 40_000), (discharging, 35_000)];
        let strings = modules(&[sun, battery].concat());
        Chain::new()
            .who("Fronius", "Gen24", "F-1")
            .model(103, &inverter(2600, 100_000, RUNNING))
            .model(160, &strings)
            .model(124, &storage)
            .end()
    };
    let device = Device::plug_in().await?;
    device.put(1, BASE, &with_battery(0, 700));
    // One without a battery, one of somebody else with four strings, and one
    // that tells of two strings only.
    let four = [(1, 1000), (2, 2000), (3, 3000), (4, 4000)];
    let others = Chain::new()
        .who("Fronius", "Primo", "F-2")
        .model(103, &inverter(10, 1000, RUNNING))
        .model(160, &modules(&four))
        .who("Sunmaker", "Large", "S-4")
        .model(103, &inverter(10, 1000, RUNNING))
        .model(160, &modules(&four))
        .model(124, &storage)
        .who("Fronius", "Small", "F-3")
        .model(103, &inverter(10, 1000, RUNNING))
        .model(160, &modules(&four[..2]))
        .model(124, &storage)
        .end();
    device.put(2, BASE, &others);
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1, 2])?])?;
    home.until_they_are(&[
        ("sensor.gen24_string_2_power", "500"),
        ("sensor.gen24_battery_power", "700"),
        ("sensor.gen24_state_of_charge", "55"),
        ("sensor.gen24_battery_charging_energy_total", "40"),
        ("sensor.gen24_battery_discharging_energy_total", "35"),
        ("sensor.primo_string_4_power", "4"),
        ("sensor.large_string_4_power", "4"),
        ("sensor.small_string_2_power", "2"),
    ])
    .await?;
    assert_eq!(home.state("sensor.gen24_string_3_power"), None);
    assert_eq!(home.state("sensor.primo_battery_power"), None);
    assert_eq!(home.state("sensor.large_battery_power"), None);
    device.put(1, BASE, &with_battery(900, 0));
    home.until_it_is("sensor.gen24_battery_power", "-900")
        .await?;
    adapter.stop().await;
    home.stop().await
}

/// A home that took the battery of a Fronius for two more strings does not keep
/// those.
#[tokio::test]
async fn what_was_taken_for_strings_goes_when_it_is_a_battery() -> TestResult {
    let five = [
        (1500, 90_000),
        (500, 30_000),
        (300, 20_000),
        (0, 40_000),
        (700, 35_000),
    ];
    let chain = || {
        Chain::new()
            .who("Fronius", "Gen24", "F-1")
            .model(103, &inverter(2600, 100_000, RUNNING))
            .model(160, &modules(&five))
    };
    let mut device = Device::plug_in().await?;
    device.put(1, BASE, &chain().end());
    let home = home()?;
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_it_is("sensor.gen24_string_5_power", "700")
        .await?;
    adapter.stop().await;
    let mut storage = vec![0xFFFF; 24];
    storage[6] = 55;
    storage[20] = 0;
    device.put(1, BASE, &chain().model(124, &storage).end());
    let adapter = look_after(&home, vec![place(&device, &[1])?])?;
    home.until_they_are(&[
        ("sensor.gen24_battery_power", "700"),
        ("sensor.gen24_string_3_power", "300"),
    ])
    .await?;
    for string in [1, 2, 3, 4, 5] {
        for what in ["power", "energy", "voltage", "current"] {
            let id = format!("sensor.gen24_string_{string}_{what}");
            assert_eq!(home.state(&id).is_some(), string < 4, "{id}");
        }
    }
    // It says nothing of its battery for a while, and then again.
    for (model, is_there) in [(None, true), (Some(&storage), false)] {
        device.unplug().await;
        home.until_it_is("sensor.gen24_string_1_power", "unavailable")
            .await?;
        let chain = model.map_or_else(chain, |model| chain().model(124, model));
        device.put(1, BASE, &chain.end());
        device.plug_in_again().await?;
        home.until_it_is("sensor.gen24_string_1_power", "1500")
            .await?;
        within("the last string", async {
            while home.state("sensor.gen24_string_5_power").is_some() != is_there {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await?;
    }
    adapter.stop().await;
    home.stop().await
}
