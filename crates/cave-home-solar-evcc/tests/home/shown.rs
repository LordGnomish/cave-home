// SPDX-License-Identifier: Apache-2.0
//! What the home has of evcc.

use crate::evcc::{Lines, SmallEvcc, home, listen, noon};
use cave_home_energy::testing::TestResult;
use cave_home_energy::{Address, Lang};
use cave_home_solar_evcc::home::{Evcc, EvccConfig};
use serde_json::json;

const HOUSE: [(&str, &str); 23] = [
    ("sensor.home_grid_power", "-320.4"),
    ("sensor.home_energy_from_the_grid", "1200.5"),
    ("sensor.home_energy_to_the_grid", "3400.25"),
    ("sensor.home_solar_power", "6100"),
    ("sensor.home_solar_energy", "9000.5"),
    ("sensor.home_home_power", "480"),
    ("sensor.home_battery_power", "-1500"),
    ("sensor.home_battery_state_of_charge", "71"),
    ("sensor.home_energy_from_the_battery", "400"),
    ("sensor.home_energy_into_the_battery", "450.5"),
    ("sensor.garage_charging_power", "3800"),
    ("sensor.garage_status", "charging"),
    ("sensor.garage_energy_since_plugging_in", "5.4"),
    ("sensor.garage_total_energy", "2100.75"),
    ("sensor.garage_car_state_of_charge", "54"),
    ("select.garage_mode", "smart"),
    ("select.garage_always_charge", "off"),
    ("number.garage_charge_limit", "80"),
    ("number.garage_minimum_current", "6"),
    ("number.garage_maximum_current", "16"),
    ("sensor.carport_status", "disconnected"),
    ("select.carport_mode", "off"),
    ("number.carport_charge_limit", "0"),
];

#[tokio::test]
async fn a_house_and_its_charge_points() -> TestResult {
    let evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_they_are(&HOUSE).await?;
    // There is no car at the carport, and its meter has counted nothing.
    assert_eq!(home.state("sensor.carport_car_state_of_charge"), None);
    assert_eq!(home.state("sensor.carport_total_energy"), None);

    let has = |id, name| home.attribute(id, name);
    assert_eq!(has("sensor.garage_status", "vehicle"), json!("Blue car"));
    let options = has("select.garage_mode", "options");
    assert_eq!(options, json!(["off", "smart", "now"]));
    let options = has("select.garage_always_charge", "options");
    assert_eq!(options, json!(["off", "on", "once"]));
    let limit = "number.garage_charge_limit";
    assert_eq!(has(limit, "min"), json!(0.0));
    assert_eq!(has(limit, "max"), json!(100.0));
    assert_eq!(has(limit, "unit_of_measurement"), json!("%"));
    let current = "number.garage_maximum_current";
    assert_eq!(has(current, "min"), json!(6.0));
    assert_eq!(has(current, "device_class"), json!("current"));
    let session = has("sensor.garage_energy_since_plugging_in", "state_class");
    assert_eq!(session, json!("total_increasing"));

    let devices = home.home.devices().list();
    let named = |name: &str| {
        let mut devices = devices.iter();
        devices.find(|device| device.name.as_deref() == Some(name))
    };
    let house = named("Home").ok_or("no house")?;
    assert_eq!(house.sw_version.as_deref(), Some("0.321.1"));
    let garage = named("Garage").ok_or("no garage")?;
    for device in [house, garage] {
        assert_eq!(device.manufacturer.as_deref(), Some("evcc"));
    }
    assert_eq!(garage.via_device_id.as_ref(), Some(&house.id));
    let entity = home.home.entities().get("select.garage_mode");
    let unique_id = entity.map(|entity| entity.unique_id);
    assert_eq!(unique_id.as_deref(), Some("evcc_loadpoint_1_mode"));
    adapter.stop().await;
    // It has ended when that returns.
    assert_eq!(
        home.state("sensor.garage_status").as_deref(),
        Some("unavailable")
    );
    home.stop().await
}

#[tokio::test]
async fn every_change_is_heard() -> TestResult {
    let evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_they_are(&HOUSE).await?;
    evcc.change("pvPower", &json!(5200.5));
    // Only what has changed, laid over what there was.
    evcc.say(r#"{"grid": {"power": 41}}"#);
    evcc.say(r#"{"battery.power": 250}"#);
    evcc.change("loadpoints.0.charging", &json!(false));
    evcc.change("loadpoints.0.vehicleSoc", &json!(null));
    evcc.change("loadpoints.1.connected", &json!(true));
    // For others.
    evcc.say(r#"{"log": {"message": "hello"}, "forecast.solar": {"scale": 2}}"#);
    evcc.say("no JSON");
    evcc.say("[1, 2]");
    evcc.say(r#"{"loadpoints.99999999.chargePower": 1, "loadpoints.x.mode": "now", "": 1}"#);
    home.until_they_are(&[
        ("sensor.home_solar_power", "5200.5"),
        ("sensor.home_grid_power", "41"),
        ("sensor.home_energy_from_the_grid", "1200.5"),
        ("sensor.home_battery_power", "250"),
        ("sensor.home_battery_state_of_charge", "71"),
        ("sensor.garage_status", "connected"),
        ("sensor.garage_car_state_of_charge", "unknown"),
        ("sensor.carport_status", "connected"),
    ])
    .await?;
    assert_eq!(home.home.devices().list().len(), 3);
    let asked = evcc.device.asked();
    assert_eq!(asked, [], "it tells of everything by itself");
    adapter.stop().await;
    home.stop().await
}

/// An older evcc, without a line, in Turkish: other modes, the state in
/// another object, and the battery next to a list of its parts.
#[tokio::test]
async fn an_older_evcc_is_asked() -> TestResult {
    let state = |power: i32| {
        json!({ "result": {
            "siteTitle": "Ev",
            "grid": { "power": power },
            "pvPower": 0,
            "batteryPower": 600,
            "batterySoc": 45,
            "batteryEnergy": 12.5,
            "battery": [{ "power": 600, "soc": 45 }],
            "loadpoints": [{
                "title": "", "mode": "pv", "connected": true, "charging": false,
                "chargePower": 0, "chargedEnergy": 1500, "minCurrent": 6, "maxCurrent": 16
            }]
        }})
    };
    let evcc = SmallEvcc::start(state(310), Lines::None).await?;
    let home = home()?;
    let address = Address::read(&evcc.device.address.to_string(), 80)?;
    let config = EvccConfig {
        language: Lang::Tr,
        pace: cave_home_energy::testing::quick(),
        ..EvccConfig::at(address)
    };
    let adapter = Evcc::start(config, &home.home)?;
    home.until_they_are(&[
        ("sensor.ev_sebeke_gucu", "310"),
        ("sensor.ev_batarya_gucu", "600"),
        ("sensor.ev_batarya_dolulugu", "45"),
        ("sensor.ev_bataryadan_alinan_enerji", "12.5"),
        ("sensor.sarj_noktasi_1_durum", "connected"),
        ("select.sarj_noktasi_1_mod", "pv"),
        ("sensor.sarj_noktasi_1_takildigindan_beri_enerji", "1.5"),
    ])
    .await?;
    let options = home.attribute("select.sarj_noktasi_1_mod", "options");
    assert_eq!(options, json!(["off", "pv", "minpv", "now"]));
    // There it is a mode, and no setting of its own.
    assert!(!home.shown().iter().any(|(id, _)| id.contains("her_zaman")));
    evcc.becomes(state(290));
    home.until_it_is("sensor.ev_sebeke_gucu", "290").await?;
    adapter.stop().await;
    home.stop().await
}

/// A heat pump that is only switched on and off, in a house without a meter
/// and without a battery.
#[tokio::test]
async fn a_charge_point_can_be_a_heat_pump() -> TestResult {
    let state = json!({
        "battery": null,
        "grid": null,
        "batteryPower": 0,
        "batterySoc": 0,
        "pvPower": 1200,
        "loadpoints": [{
            "title": "Hot water",
            "alwaysCharge": "off",
            "chargerFeatureHeating": true,
            "chargerFeatureSwitchDevice": true,
            "connected": true,
            "charging": true,
            "chargePower": 700,
            "limitSoc": 55,
            "vehicleSoc": 48.5,
            "minCurrent": 6,
            "maxCurrent": 16,
            "mode": "smart"
        }]
    });
    let evcc = SmallEvcc::start(state, Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_it_is("select.hot_water_mode", "smart").await?;
    let shown = home.shown();
    let ids: Vec<&str> = shown.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "select.hot_water_mode",
            "sensor.evcc_solar_power",
            "sensor.hot_water_charging_power",
            "sensor.hot_water_status",
        ]
    );
    adapter.stop().await;
    home.stop().await
}

/// The only inverter is off at night, and evcc says 0 for all it has made.
#[tokio::test]
async fn a_counter_that_is_not_read_stays_as_it_is() -> TestResult {
    let evcc = SmallEvcc::start(noon(), Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_they_are(&HOUSE).await?;
    evcc.change("pvEnergy", &json!(0));
    evcc.change("pvPower", &json!(0));
    home.until_it_is("sensor.home_solar_power", "0").await?;
    let made = home.state("sensor.home_solar_energy");
    assert_eq!(made.as_deref(), Some("9000.5"));
    adapter.stop().await;
    home.stop().await
}

/// Somebody has switched it off in the settings of evcc: it keeps its place, so
/// that the others keep theirs, and says nothing.
#[tokio::test]
async fn a_charge_point_that_is_switched_off_is_not_there() -> TestResult {
    let mut state = noon();
    state["loadpoints"][0] = json!({ "title": "Garage", "disabled": true });
    let evcc = SmallEvcc::start(state, Lines::Open).await?;
    let home = home()?;
    let adapter = listen(&home, &evcc)?;
    home.until_it_is("select.carport_mode", "off").await?;
    let shown = home.shown();
    assert!(
        !shown.iter().any(|(id, _)| id.contains("garage")),
        "{shown:?}"
    );
    let entity = home.home.entities().get("select.carport_mode");
    let unique_id = entity.map(|entity| entity.unique_id);
    assert_eq!(unique_id.as_deref(), Some("evcc_loadpoint_2_mode"));
    adapter.stop().await;
    home.stop().await
}
