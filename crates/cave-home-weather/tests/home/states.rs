// SPDX-License-Identifier: Apache-2.0
//! `weather.home`, its service, and the start and the stop.

use crate::support::{
    HOME, MORNING, Rig, Scratch, Server, TestResult, contact, forecast, good, holds, hours,
    minutes, oslo, reply, state, until,
};
use cave_home_hub::{Home, TestClock};
use cave_home_weather::{ATTRIBUTION, Contact, Weather, WeatherConfig};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;

/// The names, units and numbers of Home Assistant.
#[tokio::test]
async fn the_weather_at_home() -> TestResult {
    let server = Server::new(|_| good("lightrain")).await?;
    let rig = Rig::new(&server).await?;
    rig.until("rainy").await?;
    let state = rig.home.states().get(HOME).ok_or("no weather")?;
    let attributes: Value = state.attributes.into_iter().collect();
    // In the first minute of the test, which has a clock that goes on.
    let last_answer = attributes["last_answer"].clone();
    let text = last_answer.as_str().unwrap_or_default();
    assert!(text.starts_with("2027-01-05T06:0"), "{text}");
    assert!(ATTRIBUTION.contains("https://creativecommons.org/licenses/by/4.0/"));
    assert_eq!(
        attributes,
        json!({
            "temperature": 0.0,
            "temperature_unit": "°C",
            "humidity": 80,
            "pressure_unit": "hPa",
            "wind_speed": 9.0,
            "wind_speed_unit": "km/h",
            "visibility_unit": "km",
            "precipitation_unit": "mm",
            "attribution": ATTRIBUTION,
            "last_answer": last_answer,
            "supported_features": 3,
            "friendly_name": "Home",
        })
    );
    rig.stop().await?;
    Ok(())
}

/// Hour by hour, with nothing new from the internet, until nothing is left.
#[tokio::test]
async fn a_day_without_internet() -> TestResult {
    let mut day = hours(MORNING, 24, "cloudy");
    day[3].1 = "rain";
    day[20].1 = "clearsky_night";
    let text = forecast(&day);
    let server = Server::new(move |_| reply("200 OK", &holds(MORNING, 30), &text)).await?;
    let rig = Rig::new(&server).await?;
    rig.until("cloudy").await?;
    server.stop();
    // Everybody looks at a clock that was set within a minute.
    let to = |count| {
        rig.hands.set(MORNING + minutes(count));
        rig.hands.pass(minutes(1));
    };
    for (hours, expected) in [
        (3_u32, "rainy"),
        (4, "cloudy"),
        (20, "clear-night"),
        (23, "cloudy"),
    ] {
        to(u64::from(hours) * 60);
        rig.until(expected).await?;
        until(|| rig.attribute(HOME, "temperature") == json!(f64::from(hours))).await?;
        assert_eq!(
            rig.forecast("hourly").await?.len(),
            24 - usize::try_from(hours)?
        );
    }
    to(24 * 60);
    rig.until("unavailable").await?;
    // A clock that was wrong is put right.
    to(3 * 60);
    rig.until("rainy").await?;
    rig.stop().await?;
    Ok(())
}

#[tokio::test]
async fn what_is_to_come() -> TestResult {
    let mut day = hours(MORNING, 31, "cloudy");
    day[2].2 = 0.4;
    let text = forecast(&day);
    let server = Server::new(move |_| reply("200 OK", "", &text)).await?;
    let rig = Rig::new(&server).await?;
    rig.until("cloudy").await?;
    let hourly = rig.forecast("hourly").await?;
    assert_eq!(
        hourly[2],
        json!({
            "datetime": "2027-01-05T08:00:00+00:00",
            "condition": "cloudy",
            "temperature": 2.0,
            "humidity": 80,
            "wind_speed": 9.0,
            "precipitation": 0.4,
        })
    );
    let day = |date: &str, high: f64, low: f64, rain: f64| {
        json!({
            "datetime": format!("{date}T12:00:00+00:00"),
            "condition": "cloudy",
            "temperature": high,
            "templow": low,
            "humidity": 80,
            "wind_speed": 9.0,
            "precipitation": rain,
        })
    };
    assert_eq!(
        rig.forecast("daily").await?,
        [
            day("2027-01-05", 17.0, 0.0, 0.4),
            day("2027-01-06", 30.0, 18.0, 0.0),
        ]
    );
    for (data, expected) in [
        (json!({}), "`type`"),
        (
            json!({ "type": "weekly" }),
            "takes `daily` or `hourly` for `type`",
        ),
        (json!({ "type": 1 }), "takes `daily` or `hourly` for `type`"),
        (json!({ "type": "twice_daily" }), "one for hours (`hourly`)"),
        (json!({ "type": "daily", "days": 3 }), "days"),
    ] {
        let mut data = data;
        data["entity_id"] = json!(HOME);
        let shown = data.to_string();
        let told = rig.ask(data).await.err().ok_or("it was answered")?;
        assert!(told.to_string().contains(expected), "{shown}: {told}");
    }
    rig.stop().await?;
    Ok(())
}

fn has_no_service(home: &Home) -> bool {
    let all = home.services().services();
    all.get("weather").is_none_or(HashMap::is_empty)
}

/// A symbol that nobody knows yet does not become some other weather.
#[tokio::test]
async fn a_new_symbol() -> TestResult {
    let server = Server::new(|_| good("rainbow")).await?;
    let rig = Rig::new(&server).await?;
    rig.until("unknown").await?;
    until(|| rig.attribute(HOME, "temperature") == 0.0).await?;
    rig.stop().await?;
    Ok(())
}

/// Settings that make no sense. Nothing is there then.
#[tokio::test]
async fn a_home_without_a_place() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home(&TestClock::at(MORNING), "UTC")?;
    let service = |service: &str| -> Result<WeatherConfig, crate::support::TestError> {
        Ok(WeatherConfig {
            contact: contact()?,
            place: Some(oslo()?),
            service: service.to_owned(),
        })
    };
    for (config, expected) in [
        (
            WeatherConfig::new(contact()?),
            "your home does not know where it is, and so not which weather it has — give it its \
             latitude and longitude",
        ),
        (
            service("example.org")?,
            "the address of a weather service has to begin with `https://`",
        ),
        (
            service("http://example.org/")?,
            "the address of a weather service has to begin with `https://`",
        ),
    ] {
        let told = Weather::start(config, home.clone()).await.err();
        assert_eq!(told.map(|told| told.to_string()).as_deref(), Some(expected));
    }
    assert!(home.states().all(Some("weather")).is_empty());
    home.stop().await?;
    Ok(())
}

/// The place that the clock of the home knows is taken when none is given.
#[tokio::test]
async fn the_place_of_the_clock() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let scratch = Scratch::new()?;
    let home = scratch.home(&TestClock::at(MORNING), "UTC")?;
    home.clock().set_place(Some(oslo()?));
    let config = WeatherConfig {
        contact: contact()?,
        place: None,
        service: server.address("/complete"),
    };
    let weather = Weather::start(config, home.clone()).await?;
    until(|| state(&home, HOME) == "fog").await?;
    assert!(
        server.last().contains("?lat=59.91&lon=10.75 "),
        "{}",
        server.last()
    );
    weather.stop().await;
    home.stop().await?;
    Ok(())
}

/// A second stop does nothing, and a second start takes over. A name that a
/// person has given stays.
#[tokio::test]
async fn a_second_start() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let rig = Rig::new(&server).await?;
    rig.until("fog").await?;
    rig.home.entities().rename(HOME, Some("Outside"))?;
    let config = WeatherConfig {
        contact: contact()?,
        place: Some(oslo()?),
        service: server.address("/complete"),
    };
    rig.weather.stop().await;
    rig.weather.stop().await;
    assert_eq!(rig.state(HOME), "unavailable");
    assert!(has_no_service(&rig.home) && rig.forecast("daily").await.is_err());
    let again = Weather::start(config, rig.home.clone()).await?;
    assert_eq!(rig.state(HOME), "fog", "it was kept");
    assert_eq!(rig.attribute(HOME, "friendly_name"), "Outside");
    again.stop().await;
    assert_eq!(server.count(), 1);
    rig.stop().await?;
    Ok(())
}

/// The home stops first, which is the wrong order, and nothing hangs.
#[tokio::test]
async fn a_home_that_stops_first() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let scratch = Scratch::new()?;
    let home = scratch.home(&TestClock::at(MORNING), "UTC")?;
    let config = WeatherConfig {
        contact: contact()?,
        place: Some(oslo()?),
        service: server.address("/"),
    };
    let weather = Weather::start(config.clone(), home.clone()).await?;
    home.stop().await?;
    weather.stop().await;
    let told = Weather::start(config, home).await.err();
    assert_eq!(
        told.map(|told| told.to_string()).as_deref(),
        Some("your home does not look after the weather any more")
    );
    Ok(())
}

/// Nobody holds the weather any more: it ends by itself, and nobody is asked.
#[tokio::test]
async fn weather_that_is_dropped() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let scratch = Scratch::new()?;
    let hands = TestClock::at(MORNING);
    let home = scratch.home(&hands, "UTC")?;
    let config = WeatherConfig {
        contact: contact()?,
        place: Some(oslo()?),
        service: server.address("/"),
    };
    let weather = Weather::start(config, home.clone()).await?;
    until(|| state(&home, HOME) == "fog").await?;
    drop(weather);
    until(|| has_no_service(&home)).await?;
    hands.pass(minutes(24 * 60));
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!((state(&home, HOME).as_str(), server.count()), ("fog", 1));
    home.stop().await?;
    Ok(())
}

/// Whoever does not want the weather any more has nothing of it in the home and
/// on its disk. A home that never had it is as it was.
#[tokio::test]
async fn a_home_that_forgets_the_weather() -> TestResult {
    let server = Server::new(|_| good("fog")).await?;
    let rig = Rig::new(&server).await?;
    rig.until("fog").await?;
    let file = rig.scratch.path().join("weather-kept.json");
    until(|| file.exists()).await?;
    rig.weather.stop().await;
    assert!(file.exists() && rig.home.states().get(HOME).is_some());
    for _ in 0..2 {
        Weather::forget(&rig.home).await?;
        assert!(!file.exists() && rig.home.states().get(HOME).is_none());
    }
    assert!(rig.home.states().get("cover.skylight").is_some());
    assert_eq!(server.count(), 1, "nobody is asked for that");
    rig.stop().await?;
    Ok(())
}

/// A mail address or the address of a page. Nothing else gets into a request.
#[test]
fn whom_the_service_can_reach() -> TestResult {
    let long = format!("{}@example.org", "a".repeat(300));
    for good in [
        "ada@home.example.org",
        " ada.l+home@mail.example.org ",
        "https://home.example.org/about",
    ] {
        Contact::new(good).map_err(|error| format!("{good}: {error}"))?;
    }
    for wrong in [
        "",
        "ada",
        "ada@",
        "@example.org",
        "ada@home",
        "ada@example..org",
        "ada@@example.org",
        "ada@example.org\r\nx: y",
        "ada (home)@example.org",
        "ad\u{e4}@example.org",
        "ada@example.org, ben@example.org",
        "ftp://example.org/",
        "https://",
        "https://ada@example.org/",
        "https://:secret@example.org/",
        &long,
    ] {
        let told = Contact::new(wrong).err().ok_or(wrong)?;
        assert_eq!(
            told.to_string(),
            "a weather service wants to know whom it can reach about your home: a mail address, \
             or the address of a page"
        );
    }
    // Somebody has copied it from a page, and nobody can be reached there.
    for (contact, example) in [
        ("somebody@example.org", "example.org"),
        ("ada@EXAMPLE.com", "example.com"),
        ("https://example.net/ada", "example.net"),
    ] {
        let told = Contact::new(contact).err().ok_or(contact)?;
        assert_eq!(
            told.to_string(),
            format!(
                "nobody can be reached at an address of `{example}`, which is only an example — \
                 write your own mail address, or the address of your own page"
            )
        );
    }
    assert_eq!(format!("{:?}", contact()?), "Contact(..)");
    Ok(())
}
