// SPDX-License-Identifier: Apache-2.0
//! What a home does with messages that are not as they should be, and with
//! stations that say nothing any more.

use crate::support::{Hub, TestResult};
use cave_home_garden::Lang;
use cave_home_garden::ecowitt::{Heard, MOST_STATIONS, StationsConfig};
use cave_home_hub::Event;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const STATION: [(&str, &str); 3] = [
    ("PASSKEY", "5E005301"),
    ("stationtype", "GW2000A_V3.1.2"),
    ("model", "GW2000A"),
];

fn with<'a>(fields: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    [&STATION, fields].concat()
}

/// The original answers such a message with an error and has nothing of it.
#[tokio::test]
async fn one_value_that_is_none_does_not_take_the_others_along() -> TestResult {
    let hub = Hub::new()?;
    let message = with(&[
        ("tempf", ""),
        ("humidity", "0"),
        ("windspeedmph", "--"),
        ("windgustmph", "10.00"),
        ("solarradiation", "nan"),
        ("temp1f", "68.0"),
        ("humidity1", "0"),
        ("baromrelin", "1e999"),
        ("something_new", "5"),
    ]);
    assert_eq!(hub.hear(&message), Heard::Taken);
    for (name, state) in [
        ("outdoor_temperature", "unknown"),
        ("humidity", "0"),
        ("wind_speed", "unknown"),
        ("wind_gust", "16.1"),
        ("feels_like_temperature", "unknown"),
        ("windchill", "unknown"),
        ("dewpoint", "unknown"),
        ("solar_radiation", "unknown"),
        ("solar_lux", "unknown"),
        ("temperature_1", "20.0"),
        ("humidity_1", "0"),
        ("dewpoint_1", "unknown"),
        ("relative_pressure", "unknown"),
    ] {
        let id = format!("sensor.gw2000a_{name}");
        assert_eq!(hub.state(&id).as_deref(), Some(state), "{id}");
    }
    assert_eq!(hub.home.own_entities("ecowitt").len(), 13);
    hub.stop().await
}

/// A rule that asks whether it is calm hears that nobody knows.
#[tokio::test]
async fn there_is_no_less_than_no_wind_and_no_rain() -> TestResult {
    let hub = Hub::new()?;
    let message = with(&[
        ("windspeedmph", "-1.00"),
        ("windgustmph", "-0.01"),
        ("rainratein", "-9999"),
        ("dailyrainin", "-0.100"),
        ("solarradiation", "-1.5"),
        ("tempf", "-9.40"),
        ("humidity", "50"),
        ("uv", "-1"),
        ("winddir", "-90"),
        ("pm25_ch1", "-1.0"),
        ("soilmoisture1", "-1"),
        ("co2_batt", "-1"),
        // The snow is lower than when somebody has set it to nothing.
        ("depth_ch1", "-12"),
    ]);
    assert_eq!(hub.hear(&message), Heard::Taken);
    for (name, state) in [
        ("wind_speed", "unknown"),
        ("wind_gust", "unknown"),
        ("rain_rate", "unknown"),
        ("daily_rain", "unknown"),
        ("solar_radiation", "unknown"),
        ("solar_lux", "unknown"),
        ("outdoor_temperature", "-23.0"),
        ("feels_like_temperature", "unknown"),
        ("windchill", "unknown"),
        ("uv_index", "unknown"),
        ("wind_direction", "unknown"),
        ("pm2_5_1", "unknown"),
        ("soil_moisture_1", "unknown"),
        ("wh45_battery", "unknown"),
        ("current_depth_1", "-12"),
    ] {
        let id = format!("sensor.gw2000a_{name}");
        assert_eq!(hub.state(&id).as_deref(), Some(state), "{id}");
    }
    // Nor does anybody know how warm it feels in such air.
    let message = with(&[
        ("tempf", "95.0"),
        ("humidity", "-9999"),
        ("windspeedmph", "1.0"),
    ]);
    assert_eq!(hub.hear(&message), Heard::Taken);
    for name in ["humidity", "feels_like_temperature", "dewpoint"] {
        let id = format!("sensor.gw2000a_{name}");
        assert_eq!(hub.state(&id).as_deref(), Some("unknown"), "{id}");
    }
    hub.stop().await
}

#[tokio::test]
async fn what_is_from_no_station_is_not_taken() -> TestResult {
    let hub = Hub::new()?;
    let long = "x".repeat(100);
    for message in [
        vec![],
        vec![("tempf", "50.0")],
        vec![("PASSKEY", ""), ("model", "GW2000A"), ("tempf", "50.0")],
        vec![("PASSKEY", "a b"), ("model", "GW2000A"), ("tempf", "50.0")],
        vec![("PASSKEY", &long), ("model", "GW2000A"), ("tempf", "50.0")],
        vec![("PASSKEY", "5E005301"), ("tempf", "50.0")],
        vec![("PASSKEY", "5E005301"), ("model", " "), ("tempf", "50.0")],
    ] {
        assert_eq!(hub.hear(&message), Heard::NoStation, "{message:?}");
    }
    assert_eq!(hub.home.own_entities("ecowitt").len(), 0);
    hub.stop().await
}

/// Whoever knows the address cannot fill the home with stations.
#[tokio::test]
async fn there_is_room_for_some_stations() -> TestResult {
    let hub = Hub::new()?;
    let keys: Vec<String> = (0..=MOST_STATIONS)
        .map(|n| format!("5E0053{n:02}"))
        .collect();
    for (number, key) in keys.iter().enumerate() {
        let message = [
            ("PASSKEY", &**key),
            ("model", "GW2000A"),
            ("humidity", "50"),
        ];
        let expected = if number < MOST_STATIONS {
            Heard::Taken
        } else {
            Heard::TooMany
        };
        assert_eq!(hub.hear(&message), expected, "{number}");
    }
    // Those that are there go on.
    let message = [
        ("PASSKEY", &*keys[0]),
        ("model", "GW2000A"),
        ("humidity", "51"),
    ];
    assert_eq!(hub.hear(&message), Heard::Taken);
    assert_eq!(hub.state("sensor.gw2000a_humidity").as_deref(), Some("51"));
    assert_eq!(hub.home.own_entities("ecowitt").len(), MOST_STATIONS);
    // Also after a restart it is not more than that.
    let hub = hub.restart().await?;
    let message = [
        ("PASSKEY", "5E0053FF"),
        ("model", "GW2000A"),
        ("humidity", "50"),
    ];
    assert_eq!(hub.hear(&message), Heard::TooMany);
    hub.stop().await
}

/// One that has gone for good gives its place to a new one, and the others stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_that_is_gone_makes_room() -> TestResult {
    let hub = Hub::with(StationsConfig {
        gone_after: Duration::from_secs(2),
        ..StationsConfig::default()
    })?;
    let says = |number: usize| {
        let key = format!("5E0053{number:02}");
        hub.hear(&[("PASSKEY", &key), ("model", "GW2000A"), ("humidity", "50")])
    };
    let is_there = |number: usize| {
        let start = format!("5E0053{number:02}-");
        let mut own = hub.home.own_entities("ecowitt").into_iter();
        own.any(|one| one.unique_id().starts_with(&start))
    };
    for number in 0..MOST_STATIONS {
        assert_eq!(says(number), Heard::Taken);
    }
    assert_eq!(says(MOST_STATIONS), Heard::TooMany);
    // The first one is silent, and all the others go on.
    let end = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < end {
        for number in 1..MOST_STATIONS {
            assert_eq!(says(number), Heard::Taken);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // As long as nobody needs its place it is not forgotten.
    assert!(is_there(0));
    assert_eq!(says(MOST_STATIONS), Heard::Taken);
    assert!(!is_there(0));
    assert!((1..=MOST_STATIONS).all(is_there));
    assert_eq!(says(0), Heard::TooMany);
    hub.stop().await
}

/// No news is not good weather.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_station_that_says_nothing_is_not_available() -> TestResult {
    let hub = Hub::with(StationsConfig {
        silent_after: Duration::from_millis(1500),
        ..StationsConfig::default()
    })?;
    let (gust, bed) = ("sensor.gw2000a_wind_gust", "sensor.gw2000a_soil_moisture_1");
    hub.hear(&with(&[("windgustmph", "0.00"), ("soilmoisture1", "40")]));
    assert_eq!(hub.state(gust).as_deref(), Some("0.0"));
    // The station is there, and one of its sensors is not. The other one is all along.
    let gone = Arc::new(AtomicUsize::new(0));
    let counter = gone.clone();
    let hears = Arc::new(move |event: &Event| {
        let data = &event.data;
        if data["entity_id"] == gust && data["new_state"]["state"] == "unavailable" {
            counter.fetch_add(1, Ordering::Relaxed);
        }
    });
    let listening = hub.home.bus().async_listen_dyn("state_changed", hears);
    let end = tokio::time::Instant::now() + Duration::from_millis(2500);
    while tokio::time::Instant::now() < end {
        hub.hear(&with(&[("windgustmph", "0.00")]));
        assert_eq!(hub.state(gust).as_deref(), Some("0.0"));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(hub.state(bed).as_deref(), Some("unavailable"));
    assert_eq!(gone.load(Ordering::Relaxed), 0);
    // And now nothing of it is.
    hub.until_it_is(gust, "unavailable").await?;
    assert_eq!(gone.load(Ordering::Relaxed), 1);
    drop(listening);
    // It is back.
    hub.hear(&with(&[("windgustmph", "20.00"), ("soilmoisture1", "39")]));
    assert_eq!(hub.state(gust).as_deref(), Some("32.2"));
    assert_eq!(hub.state(bed).as_deref(), Some("39"));
    hub.until_it_is(gust, "unavailable").await?;
    hub.stop().await
}

#[tokio::test]
async fn after_a_restart_nobody_knows_how_the_weather_is() -> TestResult {
    let gust = "sensor.gw2000a_wind_gust";
    let hub = Hub::new()?;
    hub.hear(&with(&[("windgustmph", "0.00")]));
    let hub = hub.restart().await?;
    assert_eq!(hub.state(gust).as_deref(), Some("unavailable"));
    hub.hear(&with(&[("windgustmph", "10.00")]));
    assert_eq!(hub.state(gust).as_deref(), Some("16.1"));
    hub.stop().await
}

/// A person has taken one out of the home. It does not come back by itself.
#[tokio::test]
async fn what_somebody_has_removed_stays_away() -> TestResult {
    let hub = Hub::new()?;
    let message = with(&[("windgustmph", "0.00"), ("humidity", "50")]);
    hub.hear(&message);
    hub.home.remove_entity("sensor.gw2000a_humidity")?;
    assert_eq!(hub.hear(&message), Heard::Taken);
    assert_eq!(hub.state("sensor.gw2000a_humidity"), None);
    assert_eq!(
        hub.state("sensor.gw2000a_wind_gust").as_deref(),
        Some("0.0")
    );
    hub.stop().await
}

#[tokio::test]
async fn the_names_are_in_the_language_of_the_home() -> TestResult {
    for (language, name, expected) in [
        (Lang::De, None, "GW2000A Bodenfeuchte 1"),
        (Lang::Tr, None, "GW2000A Toprak nemi 1"),
        (Lang::En, Some("Garden"), "Garden Soil Moisture 1"),
    ] {
        let hub = Hub::with(StationsConfig {
            language,
            name: name.map(str::to_owned),
            ..StationsConfig::default()
        })?;
        hub.hear(&with(&[("soilmoisture1", "40")]));
        let [one] = &*hub.home.own_entities("ecowitt") else {
            return Err("there is one".into());
        };
        assert_eq!(one.name().as_deref(), Some(expected));
        hub.stop().await?;
    }
    Ok(())
}

/// What stands in a message is a text for a person, and no more than that.
#[tokio::test]
async fn a_long_name_is_cut() -> TestResult {
    let hub = Hub::new()?;
    let model = format!("GW\u{7}2000{}", "A".repeat(500));
    hub.hear(&[
        ("PASSKEY", "5E005301"),
        ("model", &model),
        ("humidity", "50"),
    ]);
    let devices = hub.home.devices().list();
    let model = devices.first().and_then(|device| device.model.clone());
    assert_eq!(json!(model), json!(format!("GW2000{}", "A".repeat(58))));
    hub.stop().await
}

/// Somebody can be in the middle of a message when the home stops.
#[tokio::test]
async fn nobody_listens_any_more_after_the_stop() -> TestResult {
    let hub = Hub::new()?;
    let message = with(&[("windgustmph", "0.00")]);
    assert_eq!(hub.hear(&message), Heard::Taken);
    let (home, ear) = (hub.home.clone(), hub.ear.clone());
    let state = |home: &cave_home_hub::Home| {
        let state = home.states().get("sensor.gw2000a_wind_gust");
        state.map(|state| state.state)
    };
    hub.stations.stop().await;
    assert_eq!(state(&home).as_deref(), Some("unavailable"));
    assert_eq!(ear.hear(&crate::support::owned(&message)), Heard::Stopped);
    assert_eq!(state(&home).as_deref(), Some("unavailable"));
    home.stop().await?;
    Ok(())
}
