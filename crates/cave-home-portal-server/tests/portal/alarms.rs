// SPDX-License-Identifier: Apache-2.0
//! Smoke, gas and water where none should be are on every page until the sensor
//! says that it is over.

use crate::client::{Browser, Client};
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_portal::live::STILL_THERE;
use cave_home_portal::serving::{Address, EVENTS};
use serde_json::{Value, json};

const SMOKE: &str = "<strong>Smoke!</strong>";

/// The stream of the page that `address` is for, after the sign of life at its beginning.
async fn listen(hub: &Hub, browser: &Browser, address: &str) -> Result<Client, TestError> {
    let mut client = hub.client().await?;
    let request = browser.head(&format!("GET {address}"));
    client
        .send(request + "Accept: text/event-stream\r\n\r\n")
        .await?;
    client.head().await?;
    assert_eq!(client.part().await?.as_deref(), Some(STILL_THERE));
    Ok(client)
}

/// What the next event is about, and its part of the page.
async fn next(stream: &mut Client) -> Result<(String, String), TestError> {
    let event = stream.part().await?.ok_or("the stream has ended")?;
    let data = event.strip_prefix("data: ").ok_or("another event")?;
    let data: Value = serde_json::from_str(data)?;
    let text = |name: &str| data[name].as_str().unwrap_or_default().to_owned();
    Ok((text("entity"), text("html")))
}

#[tokio::test]
async fn smoke_is_on_every_page_until_it_is_over() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let smoke = json!({ "device_class": "smoke" });
    let sensor = hub.add("binary_sensor", "Ceiling", Some(("off", smoke.clone())))?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let kitchen = hub.home.areas().create("Kitchen")?.id;
    let hall = hub.home.areas().create("Hall")?.id;
    hub.home.entities().set_area(&sensor, Some(&kitchen))?;
    hub.home.entities().set_area(&lamp, Some(&hall))?;

    let mut browser = hub.signed_in("en").await?;
    // The smoke is in another room, and none of the two other pages shows it.
    let of_the_hall = Address::Room(hall.clone()).events();
    let of_the_lamp = Address::Device(lamp.clone()).events();
    let paths = [
        "/".to_owned(),
        format!("/room/{hall}"),
        format!("/device/{lamp}"),
    ];
    let mut streams = [
        listen(&hub, &browser, EVENTS).await?,
        listen(&hub, &browser, &of_the_hall).await?,
        listen(&hub, &browser, &of_the_lamp).await?,
    ];
    for (state, says, is_there, is_news) in [
        ("on", smoke.clone(), true, true),
        // Whatever has become of the sensor, that is not the end of the fire.
        ("unavailable", json!({}), true, false),
        ("unknown", json!({}), true, false),
        ("on", smoke.clone(), true, false),
        ("off", smoke.clone(), false, true),
    ] {
        hub.report(&sensor, state, says)?;
        for path in &paths {
            let page = browser.get(path).await?.body;
            assert_eq!(page.contains(SMOKE), is_there, "{path} {state}: {page}");
            assert_eq!(page.contains("</a> (<bdi>Kitchen</bdi>)"), is_there);
        }
        for (stream, is_home) in streams.iter_mut().zip([true, false, false]) {
            if is_news {
                let (about, html) = next(stream).await?;
                assert_eq!(about, "alarm", "{state}");
                assert_eq!(html.contains(SMOKE), is_there, "{state}: {html}");
            }
            if is_home {
                // Its tile comes after it.
                assert_eq!(next(stream).await?.0, sensor, "{state}");
            }
        }
    }
    let nobody = hub.browser("en").get("/sign-in").await?.body;
    assert!(!nobody.contains("Ceiling"), "{nobody}");
    hub.stop().await
}

/// What can wait is a tile and nothing more.
#[tokio::test]
async fn only_what_cannot_wait_is_a_danger() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.signed_in("en").await?;
    // It rains, or the air is stale.
    for class in ["moisture", "gas"] {
        let says = json!({ "device_class": class, "danger": false });
        let id = hub.add("binary_sensor", "Ding", Some(("on", says.clone())))?;
        for _ in 0..2 {
            let page = browser.get("/").await?.body;
            assert!(!page.contains("<strong>"), "{class}: {page}");
            hub.report(&id, "off", says.clone())?;
            hub.report(&id, "on", says.clone())?;
        }
        hub.home.remove_entity(&id)?;
    }
    for (domain, class, says) in [
        ("binary_sensor", "gas", Some("Gas in the air!")),
        ("binary_sensor", "carbon_monoxide", Some("Poisonous gas")),
        ("binary_sensor", "moisture", Some("Water where none")),
        ("binary_sensor", "motion", None),
        ("binary_sensor", "problem", None),
        ("binary_sensor", "battery", None),
        ("switch", "smoke", None),
    ] {
        let class_of = json!({ "device_class": class });
        let id = hub.add(domain, &format!("Ding {class}"), Some(("on", class_of)))?;
        let page = browser.get("/").await?.body;
        match says {
            Some(says) => assert!(page.contains(&format!("<strong>{says}")), "{class}: {page}"),
            None => assert!(!page.contains("<strong>"), "{class}: {page}"),
        }
        // One that has left the home says nothing more.
        hub.home.remove_entity(&id)?;
        let page = browser.get("/").await?.body;
        assert!(!page.contains("<strong>"), "{class}: {page}");
    }
    hub.stop().await
}

/// The home may be started again while there is smoke.
#[tokio::test]
async fn a_danger_from_before_the_page_was_there_is_shown() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let says = json!({ "device_class": "smoke" });
    hub.add("binary_sensor", "Ceiling", Some(("on", says)))?;
    let mut browser = hub.signed_in("tr").await?;
    let page = browser.get("/").await?.body;
    assert!(page.contains("<strong>Duman!</strong>"), "{page}");
    hub.stop().await
}
