// SPDX-License-Identifier: Apache-2.0
//! The page of one device: what it shows, what can be set on it, and what it
//! hears while it is open.

use crate::client::{Answer, Browser, Client};
use crate::serving::has_headers;
use crate::support::{Does, Hub, Scratch, TestError, TestResult};
use cave_home_hub::command::{Color, Cover, Percent, TurnOn};
use cave_home_hub::{Command, ControlError, DeviceInfo, NewEntity};
use cave_home_portal::label::Lang;
use cave_home_portal::live::{HOME_CHANGED, STILL_THERE};
use cave_home_portal::page::Problem;
use cave_home_portal::serving::PAGE_HEADERS;
use cave_home_portal::words::{self, Words};
use serde_json::{Value, json};
use std::num::NonZeroU8;
use tokio::sync::mpsc::error::TryRecvError;

static OUT_OF_REACH: ControlError = ControlError::Unreachable(String::new());

/// Set something on the page of `id` that was loaded just now.
async fn set(
    browser: &mut Browser,
    id: &str,
    word: &str,
    value: &str,
) -> Result<Answer, TestError> {
    let page = format!("/device/{id}");
    let token = browser.get("/").await?.token()?;
    let fields = [
        ("entity", id),
        ("action", word),
        ("value", value),
        ("token", &*token),
    ];
    browser.post(&page, &fields).await
}

/// `answer` must be the page about a problem that says `words` in English.
fn is_about(answer: &Answer, problem: Problem, words: Words) {
    assert_eq!(answer.status, problem.status(), "{answer:?}");
    assert!(answer.body.contains(words.text(Lang::En)), "{answer:?}");
    has_headers(answer, PAGE_HEADERS);
}

#[tokio::test]
async fn a_device_has_a_page_that_says_how_it_is_and_since_when() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = json!({
        "supported_color_modes": ["color_temp", "hs"],
        "color_mode": "hs",
        "brightness": 102,
        // One way to say a colour is enough.
        "hs_color": [120, 100],
    });
    let id = hub.add("light", "Lamp <1>", Some(("on", lamp)))?;
    let state = hub.home.states().get(&id).ok_or("no state")?;
    let since = hub.home.clock().show(state.last_changed);
    let since = format!("{}:{:02}", since.hour(), since.minute());
    for (language, on, facts, said) in [
        ("en", "On", "40% · Green", "Last change: "),
        ("de", "An", "40\u{a0}% · Grün", "Letzte Änderung: "),
        ("tr", "Açık", "%40 · Yeşil", "Son değişiklik: "),
    ] {
        let mut browser = hub.signed_in(language).await?;
        let page = browser.get(&format!("/device/{id}")).await?;
        assert_eq!(page.status, 200);
        has_headers(&page, PAGE_HEADERS);
        for part in [
            "Lamp &lt;1&gt;</h1>",
            &format!(">{on}</p>"),
            facts,
            "fill=\"#00ff00\"",
            &format!("{said}{since}</p>"),
            &format!("action=\"/device/{id}#here\""),
        ] {
            assert!(page.body.contains(part), "{language}: no {part:?}");
        }
        // Its forms are for this reader.
        let token = browser.get("/").await?.token()?;
        assert_eq!(page.token()?, token);
    }
    hub.stop().await
}

/// What the page sends arrives at the device as it is meant, in the way the
/// device knows, and the browser is back on the page.
#[tokio::test]
async fn what_is_set_on_the_page_arrives_at_the_device() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut lamp_asked) = hub.add_switched("light", "Lamp", "on", Does::AsAsked)?;
    let (blind, mut blind_asked) = hub.add_switched("cover", "Blind", "open", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let on = |brightness: Option<u8>, color: Option<Color>, effect: Option<&str>| {
        Command::TurnOn(TurnOn {
            brightness: brightness.and_then(NonZeroU8::new),
            color,
            effect: effect.map(str::to_owned),
            ..TurnOn::default()
        })
    };
    let half = |cover: fn(Percent) -> Cover| Percent::new(50).map(cover).ok_or("no percent");
    let everything = json!({
        "supported_color_modes": ["color_temp", "hs"],
        "supported_features": 4,
        "min_color_temp_kelvin": 2000,
        "max_color_temp_kelvin": 6250,
        "effect_list": ["Fire"],
        "brightness": 204,
    });
    let with_a_white = json!({
        "supported_color_modes": ["hs", "white"],
        "brightness": 204,
    });
    let slats = json!({ "current_position": 40, "current_tilt_position": 40 });
    let hs = |hue, saturation| Some(Color::Hs(hue, saturation));
    for (id, says, word, value, command) in [
        (
            &lamp,
            &everything,
            "brightness",
            "40",
            on(Some(102), None, None),
        ),
        (
            &lamp,
            &everything,
            "brightness",
            "1",
            on(Some(3), None, None),
        ),
        (
            &lamp,
            &everything,
            "white",
            "0",
            on(None, Some(Color::Kelvin(2000)), None),
        ),
        (
            &lamp,
            &everything,
            "white",
            "100",
            on(None, Some(Color::Kelvin(6250)), None),
        ),
        (
            &lamp,
            &everything,
            "colour",
            "#0000ff",
            on(None, hs(240.0, 100.0), None),
        ),
        (
            &lamp,
            &everything,
            "effect",
            "Fire",
            on(None, None, Some("Fire")),
        ),
        (&lamp, &everything, "turn_off", "", Command::OFF),
        // The white lamp, and not a white made of the coloured ones.
        (
            &lamp,
            &with_a_white,
            "colour",
            "#ffffff",
            on(Some(204), Some(Color::White), None),
        ),
        (
            &lamp,
            &with_a_white,
            "colour",
            "#ff0000",
            on(None, hs(0.0, 100.0), None),
        ),
        (&blind, &slats, "open", "", Command::Cover(Cover::Open)),
        (&blind, &slats, "stop", "", Command::Cover(Cover::Stop)),
        (&blind, &slats, "close", "", Command::Cover(Cover::Close)),
        (
            &blind,
            &slats,
            "position",
            "50",
            Command::Cover(half(Cover::Position)?),
        ),
        (
            &blind,
            &slats,
            "open_slats",
            "",
            Command::Cover(Cover::OpenTilt),
        ),
        (
            &blind,
            &slats,
            "stop_slats",
            "",
            Command::Cover(Cover::StopTilt),
        ),
        (
            &blind,
            &slats,
            "close_slats",
            "",
            Command::Cover(Cover::CloseTilt),
        ),
        (
            &blind,
            &slats,
            "slats",
            "50",
            Command::Cover(half(Cover::TiltPosition)?),
        ),
    ] {
        let state = if *id == lamp { "on" } else { "open" };
        hub.report(id, state, says.clone())?;
        let answer = set(&mut browser, id, word, value).await?;
        assert_eq!(
            answer.leads_to(),
            Some(&*format!("/device/{id}")),
            "{answer:?}"
        );
        assert_eq!(answer.header("cache-control"), Some("no-store"));
        let asked = if *id == lamp {
            &mut lamp_asked
        } else {
            &mut blind_asked
        };
        assert_eq!(asked.try_recv(), Ok(command), "{word} {value}");
        assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    }
    // A blind that is open is not asked to open.
    hub.report(&blind, "open", json!({ "current_position": 100 }))?;
    let answer = set(&mut browser, &blind, "open", "").await?;
    assert_eq!(answer.status, 303);
    assert_eq!(blind_asked.try_recv(), Err(TryRecvError::Empty));
    hub.stop().await
}

#[tokio::test]
async fn what_the_page_does_not_offer_is_not_done() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut lamp_asked) = hub.add_switched("light", "Lamp", "on", Does::AsAsked)?;
    let (door, mut door_asked) = hub.add_switched("cover", "Door", "closed", Does::AsAsked)?;
    let (gone, _) = hub.add_switched("light", "Gone", "on", Does::Nothing(&OUT_OF_REACH))?;
    let dims = json!({ "supported_color_modes": ["brightness"], "brightness": 102 });
    for id in [&lamp, &gone] {
        hub.report(id, "on", dims.clone())?;
    }
    // It says itself that it can only be opened.
    hub.report(&door, "closed", json!({ "supported_features": 1 }))?;
    let mut browser = hub.signed_in("en").await?;
    for (id, word, value) in [
        (&lamp, "brightness", "0"),
        (&lamp, "brightness", "101"),
        (&lamp, "brightness", ""),
        (&lamp, "colour", "#ff0000"),
        (&lamp, "effect", "Fire"),
        (&lamp, "unlock", ""),
        (&lamp, "", ""),
        (&door, "close", ""),
        (&door, "stop", ""),
        (&door, "position", "50"),
        (&door, "turn_on", ""),
    ] {
        let answer = set(&mut browser, id, word, value).await?;
        is_about(&answer, Problem::OldPage, words::OLD_PAGE);
    }
    let answer = set(&mut browser, "light.none", "brightness", "40").await?;
    is_about(&answer, Problem::NoDevice, words::NO_DEVICE);
    let answer = set(&mut browser, &gone, "brightness", "40").await?;
    is_about(&answer, Problem::SilentDevice, words::SILENT_DEVICE);

    // Without the token of the reader nothing is done at all.
    let fields = [
        ("entity", &*lamp),
        ("action", "brightness"),
        ("value", "40"),
    ];
    let answer = browser.post(&format!("/device/{lamp}"), &fields).await?;
    is_about(&answer, Problem::OldPage, words::OLD_PAGE);
    // Nor from the page of somebody else.
    let token = browser.get("/").await?.token()?;
    let fields = [fields[0], fields[1], fields[2], ("token", &*token)];
    let request = browser.form(&format!("/device/{lamp}"), "http://192.0.2.1", &fields);
    let answer = browser.ask(&request).await?;
    is_about(&answer, Problem::OldPage, words::OLD_PAGE);
    // A slider is not on the page of the home.
    let answer = browser.post("/action", &fields).await?;
    is_about(&answer, Problem::OldPage, words::OLD_PAGE);
    for asked in [&mut lamp_asked, &mut door_asked] {
        assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    }
    hub.home.set_available(&lamp, false)?;
    let answer = set(&mut browser, &lamp, "brightness", "40").await?;
    is_about(&answer, Problem::SilentDevice, words::SILENT_DEVICE);
    // Its page is still there and says so.
    let page = browser.get(&format!("/device/{lamp}")).await?;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("Not responding"), "{page:?}");
    assert!(!page.body.contains("type=\"range\""), "{page:?}");
    hub.stop().await
}

#[tokio::test]
async fn only_a_device_has_a_page_and_only_for_the_home() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    let robot = hub.add("vacuum", "Robot", Some(("docked", json!({}))))?;
    let page = format!("/device/{lamp}");
    let events = format!("/events?page={page}");
    // Whoever is not signed in is told nothing, not even whether there is such
    // a device.
    let mut visitor = hub.browser("en");
    for path in [&*page, "/device/light.none", &events] {
        assert_eq!(
            visitor.get(path).await?.leads_to(),
            Some("/sign-in"),
            "{path}"
        );
    }
    let fields = [("entity", &*lamp), ("action", "turn_off")];
    let answer = visitor.post(&page, &fields).await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"));

    let mut browser = hub.signed_in("en").await?;
    assert_eq!(browser.get(&page).await?.status, 200);
    let kinds = [
        ("/device/light.none", Problem::NoDevice, words::NO_DEVICE),
        // One there is no tile for.
        (
            &*format!("/device/{robot}"),
            Problem::NoDevice,
            words::NO_DEVICE,
        ),
        ("/device/", Problem::NoPage, words::NO_PAGE),
        ("/device", Problem::NoPage, words::NO_PAGE),
        ("/device/%6cight.lamp", Problem::NoPage, words::NO_PAGE),
        ("/device/light.lamp/x", Problem::NoPage, words::NO_PAGE),
        ("/events?page=/nowhere", Problem::NoPage, words::NO_PAGE),
        ("/events?x", Problem::NoPage, words::NO_PAGE),
    ];
    for (path, problem, words) in kinds {
        is_about(&browser.get(path).await?, problem, words);
    }
    hub.stop().await
}

/// Open the stream of the page of `id`, up to its sign of life.
async fn listen(hub: &Hub, browser: &Browser, id: &str) -> Result<Client, TestError> {
    let mut client = hub.client().await?;
    let request = browser.head(&format!("GET /events?page=/device/{id}")) + "\r\n";
    client.send(request).await?;
    assert_eq!(client.head().await?.status, 200);
    assert_eq!(client.part().await?.as_deref(), Some(STILL_THERE));
    Ok(client)
}

/// The next event, which must be about a device: its id and what is new.
async fn next_change(stream: &mut Client) -> Result<(String, String), TestError> {
    let event = stream.part().await?.ok_or("the stream has ended")?;
    let data = event.strip_prefix("data: ").ok_or("another event")?;
    let data: Value = serde_json::from_str(data.trim_end())?;
    let text = |name: &str| data[name].as_str().map(str::to_owned);
    Ok((
        text("entity").ok_or("no device")?,
        text("html").ok_or("no html")?,
    ))
}

/// An entity that is a part of the device `device`.
fn part_of(device: &str, domain: &str, name: &str) -> NewEntity {
    NewEntity {
        platform: "test".to_owned(),
        unique_id: format!("{device} {name}"),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: Some(DeviceInfo {
            identifiers: vec![("test".to_owned(), device.to_owned())],
            ..DeviceInfo::default()
        }),
    }
}

/// The motion sensor in the hall measures how warm it is as well.
#[tokio::test]
async fn the_page_has_and_hears_what_belongs_to_the_device() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let add = |entity: NewEntity| hub.home.add_entity(entity, None);
    let motion = add(part_of("one", "binary_sensor", "Hall motion"))?;
    let warm = add(part_of("one", "sensor", "Hall temperature"))?;
    let robot = add(part_of("one", "vacuum", "Hall robot"))?;
    let other = add(part_of("two", "sensor", "Attic temperature"))?;
    let alone = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    hub.report(&motion, "off", json!({ "device_class": "motion" }))?;
    hub.report(&warm, "21.4", json!({ "unit_of_measurement": "°C" }))?;

    let mut browser = hub.signed_in("en").await?;
    let page = browser.get(&format!("/device/{motion}")).await?;
    assert!(page.body.contains("Nothing detected"), "{page:?}");
    assert!(page.body.contains(&format!("data-entity=\"{warm}\"")));
    for id in [&robot, &other, &alone] {
        assert!(!page.body.contains(id.as_str()), "{id}");
    }
    // The other way round it is the same.
    let page = browser.get(&format!("/device/{warm}")).await?;
    assert!(page.body.contains(&format!("data-entity=\"{motion}\"")));
    // Something that is not a part of a device has no others.
    let page = browser.get(&format!("/device/{alone}")).await?;
    assert!(!page.body.contains("Also from this device"));

    let mut stream = listen(&hub, &browser, &motion).await?;
    let mut of_the_lamp = listen(&hub, &browser, &alone).await?;
    hub.report(&other, "7", json!({}))?;
    hub.report(&alone, "on", json!({}))?;
    hub.report(&warm, "22.5", json!({ "unit_of_measurement": "°C" }))?;
    hub.report(&motion, "on", json!({ "device_class": "motion" }))?;
    // Neither the attic nor the lamp.
    let (id, tile) = next_change(&mut stream).await?;
    assert_eq!(id, warm);
    assert!(tile.starts_with("<div class=\"tile\""), "{tile}");
    assert!(tile.contains("22.5 °C"), "{tile}");
    let (id, panel) = next_change(&mut stream).await?;
    assert_eq!(id, motion);
    assert!(panel.starts_with("<div class=\"panel\">"), "{panel}");
    assert!(panel.contains(">Detected</p>"), "{panel}");
    let page = browser.get(&format!("/device/{motion}")).await?;
    assert!(page.body.contains(&panel), "the page has the same");
    let (id, panel) = next_change(&mut of_the_lamp).await?;
    assert_eq!(id, alone);
    assert!(panel.contains(">On</p>"), "{panel}");

    // Another name is news for every page.
    hub.home.entities().rename(&motion, Some("Stairs"))?;
    for stream in [&mut stream, &mut of_the_lamp] {
        assert_eq!(stream.part().await?.as_deref(), Some(HOME_CHANGED));
    }
    hub.stop().await
}

/// The button of another part of the device leads back to the page it is on.
#[tokio::test]
async fn a_button_on_the_page_leads_back_to_it() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let sensor = hub.add("sensor", "Power", Some(("4", json!({}))))?;
    let (plug, mut asked) = hub.add_switched("switch", "Plug", "off", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let page = format!("/device/{sensor}");
    let token = browser.get("/").await?.token()?;
    let fields = [
        ("entity", &*plug),
        ("action", "turn_on"),
        ("token", &*token),
    ];
    let answer = browser.post(&page, &fields).await?;
    assert_eq!(answer.leads_to(), Some(&*page));
    assert_eq!(asked.try_recv(), Ok(Command::ON));
    hub.stop().await
}
