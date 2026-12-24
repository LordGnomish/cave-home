// SPDX-License-Identifier: Apache-2.0
//! The page of the home: what the home knows and its devices report, the way a
//! tile reads it.

use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_hub::{DeviceInfo, NewEntity};
use cave_home_portal::label::Lang;
use cave_home_portal::words;
use serde_json::{Value, json};

/// It is above every page and in the title of its tab.
#[tokio::test]
async fn every_page_has_the_name_of_the_home() -> TestResult {
    for (name, language, shown) in [
        (Some("Villa Çınar & Co"), "de", "Villa Çınar &amp; Co"),
        (Some("  Villa\n"), "en", "Villa"),
        // Nothing that somebody could see is no name.
        (Some(" \t "), "tr", "Evimiz"),
        (Some(""), "en", "Our home"),
        (None, "de", "Unser Zuhause"),
    ] {
        let folder = Scratch::new()?;
        let hub = Hub::start_called(name, folder.path()).await?;
        let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
        let room = hub.home.areas().create("Attic")?.id;
        let mut browser = hub.signed_in(language).await?;
        let home = browser.get("/").await?.body;
        for part in ["<title>", "<h1 dir=\"auto\">"] {
            assert!(home.contains(&format!("{part}{shown}</")), "{home}");
        }
        let entrance = hub.browser(language).get("/sign-in").await?.body;
        let problem = browser.get("/attic").await?.body;
        let gone = browser.get("/device/light.none").await?.body;
        let way_out = browser.get("/sign-out").await?.body;
        for page in [entrance, problem, gone, way_out] {
            for part in [" – ", "<bdi>"] {
                assert!(page.contains(&format!("{part}{shown}</")), "{page}");
            }
        }
        // On these the link to the home is called like it.
        for address in [format!("/device/{lamp}"), format!("/room/{room}")] {
            let page = browser.get(&address).await?.body;
            for part in [" – ", "<span dir=\"auto\">"] {
                assert!(page.contains(&format!("{part}{shown}</")), "{page}");
            }
        }
        hub.stop().await?;
    }
    Ok(())
}

/// The tile of the device `id` in the first place it has on `page`.
fn tile<'a>(page: &'a str, id: &str) -> Result<&'a str, TestError> {
    let start = format!("data-entity=\"{id}\">");
    let (_, rest) = page.split_once(&start).ok_or("no tile")?;
    let (tile, _) = rest.split_once("</li>").ok_or("no end of the tile")?;
    Ok(tile)
}

/// What the tile says under the name of the device.
fn status(tile: &str) -> Option<&str> {
    let (_, rest) = tile.split_once("<p class=\"status\" dir=\"auto\">")?;
    Some(rest.split_once("</p>")?.0)
}

/// What the button of the tile asks for.
fn action(tile: &str) -> Option<&str> {
    let (_, rest) = tile.split_once("name=\"action\" value=\"")?;
    Some(rest.split_once('"')?.0)
}

/// A kind of device, what it reports, what its tile says then and what its
/// button asks for.
type Row = (
    &'static str,
    &'static str,
    Value,
    Option<&'static str>,
    Option<&'static str>,
);

/// What blows and what plays. Both can be asked for what they have said.
fn fans_and_players() -> Vec<Row> {
    vec![
        (
            "fan",
            "on",
            json!({ "supported_features": 49, "percentage": 66 }),
            Some("On"),
            Some("turn_off"),
        ),
        (
            "fan",
            "off",
            json!({ "supported_features": 48 }),
            Some("Off"),
            Some("turn_on"),
        ),
        ("fan", "off", json!({}), Some("Off"), None),
        (
            "media_player",
            "playing",
            json!({ "supported_features": 384 }),
            Some("Playing"),
            Some("turn_off"),
        ),
        (
            "media_player",
            "paused",
            json!({ "supported_features": 256 }),
            Some("Paused"),
            Some("turn_off"),
        ),
        // A loudspeaker that is always on.
        (
            "media_player",
            "playing",
            json!({ "supported_features": 16385 }),
            Some("Playing"),
            Some("pause"),
        ),
        (
            "media_player",
            "idle",
            json!({ "supported_features": 16385 }),
            Some("On"),
            Some("play"),
        ),
        // It has not said that it can be switched on, or anything at all.
        (
            "media_player",
            "off",
            json!({ "supported_features": 256 }),
            Some("Off"),
            None,
        ),
        ("media_player", "playing", json!({}), Some("Playing"), None),
    ]
}

/// The devices that can be asked for something.
fn reports() -> Vec<Row> {
    let nothing = || json!({});
    vec![
        (
            "light",
            "on",
            json!({ "brightness": 128 }),
            Some("On"),
            Some("turn_off"),
        ),
        ("light", "off", nothing(), Some("Off"), Some("turn_on")),
        ("switch", "on", nothing(), Some("On"), Some("turn_off")),
        ("lock", "locked", nothing(), Some("Locked"), Some("unlock")),
        (
            "lock",
            "unlocked",
            nothing(),
            Some("Unlocked"),
            Some("lock"),
        ),
        // How far it is open counts, not the word (Home Assistant,
        // `current_position`: 0 is closed).
        (
            "cover",
            "open",
            json!({ "current_position": 40 }),
            Some("Open"),
            Some("close"),
        ),
        (
            "cover",
            "open",
            json!({ "current_position": 0 }),
            Some("Closed"),
            Some("open"),
        ),
        ("cover", "closed", nothing(), Some("Closed"), Some("open")),
        (
            "cover",
            "opening",
            nothing(),
            Some("Opening"),
            Some("close"),
        ),
        (
            "cover",
            "closing",
            json!({ "current_position": 60 }),
            Some("Closing"),
            Some("open"),
        ),
        ("lock", "locking", nothing(), Some("Locking"), None),
        // Two buttons; this is the first one.
        ("lock", "jammed", nothing(), Some("Jammed"), Some("lock")),
        // This gate has not said that it can be closed.
        (
            "cover",
            "open",
            json!({ "supported_features": 1 }),
            Some("Open"),
            None,
        ),
        (
            "scene",
            "2026-12-23T18:00:00+00:00",
            nothing(),
            None,
            Some("run"),
        ),
    ]
}

/// The devices that only say something, and those that say nothing.
fn measured() -> Vec<Row> {
    let nothing = || json!({});
    vec![
        (
            "climate",
            "heat",
            json!({ "current_temperature": 21.4 }),
            Some("21° · On"),
            None,
        ),
        (
            "climate",
            "off",
            json!({ "current_temperature": 18 }),
            Some("18° · Off"),
            None,
        ),
        (
            "binary_sensor",
            "on",
            json!({ "device_class": "window" }),
            Some("Open"),
            None,
        ),
        (
            "binary_sensor",
            "off",
            json!({ "device_class": "door" }),
            Some("Closed"),
            None,
        ),
        (
            "binary_sensor",
            "on",
            json!({ "device_class": "smoke" }),
            Some("Detected"),
            None,
        ),
        ("binary_sensor", "on", nothing(), Some("On"), None),
        ("binary_sensor", "off", nothing(), Some("Off"), None),
        ("camera", "streaming", nothing(), Some("On"), None),
        // What has not said how it is, what does not answer, and what has
        // reported nothing it could show.
        (
            "light",
            "unknown",
            nothing(),
            Some("Unknown"),
            Some("turn_on"),
        ),
        (
            "light",
            "unavailable",
            nothing(),
            Some("Not responding"),
            None,
        ),
        (
            "climate",
            "unknown",
            nothing(),
            Some("Not responding"),
            None,
        ),
        // One without a thermometer.
        ("climate", "heat", nothing(), Some("On"), None),
    ]
}

/// What a sensor reports with a unit, a state class, a class or none of them, and
/// what its tile says.
fn sensors() -> Vec<Row> {
    let row = |state, attributes, says| ("sensor", state, attributes, Some(says), None);
    let unit = |unit: &str| json!({ "unit_of_measurement": unit });
    let measured = || json!({ "state_class": "measurement" });
    let class = |class: &str| json!({ "device_class": class });
    let nothing = || json!({});
    vec![
        row("61.96", unit("%"), "62 %"),
        row("3", unit("kW"), "3 kW"),
        row("0.045", unit("kWh"), "0.045 kWh"),
        row("1E3", measured(), "1000"),
        // Not everything in digits is a number: the version of a program, the
        // number of a key. It is one with a unit, a state class or a class of
        // numbers (Home Assistant, frontend, `computeStateDisplay`).
        row("7.20", class("ph"), "7.2"),
        row("0042", class("aqi"), "42"),
        row("20.0", class("temperature"), "20"),
        row("nan", class("temperature"), "Not responding"),
        row("2026", class("date"), "2026"),
        row("14.10", class("enum"), "14.10"),
        row("20261224", class("timestamp"), "20261224"),
        row("007", class("uptime"), "007"),
        row("14.10", nothing(), "14.10"),
        row("0004123456", nothing(), "0004123456"),
        row("-4.25", nothing(), "-4.25"),
        row("007", unit(""), "007"),
        row("Rain", nothing(), "Rain"),
        // A number to a computer, and none to a person. A thermometer that has
        // lost its probe says this, and has measured nothing.
        row("nan", unit("°C"), "Not responding"),
        row("-inf", measured(), "Not responding"),
        row("Infinity", unit("kW"), "Not responding"),
        // Without a unit it is a word like every other.
        row("nan", nothing(), "nan"),
        row("Infinity", nothing(), "Infinity"),
    ]
}

#[tokio::test]
async fn every_kind_of_device_says_what_it_has_reported() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut rows = reports();
    rows.extend(fans_and_players());
    rows.extend(measured());
    rows.extend(sensors());
    let mut ids = Vec::new();
    for (number, (domain, state, attributes, ..)) in rows.iter().enumerate() {
        let name = format!("Thing {number}");
        ids.push(hub.add(domain, &name, Some((state, attributes.clone())))?);
    }
    let silent = hub.add("switch", "New", None)?;

    let mut browser = hub.signed_in("en").await?;
    let page = browser.get("/").await?.body;
    for ((domain, state, attributes, says, offers), id) in rows.iter().zip(&ids) {
        let tile = tile(&page, id)?;
        let what = format!("{domain} {state} {attributes}: {tile}");
        assert_eq!(status(tile), *says, "{what}");
        assert_eq!(action(tile), *offers, "{what}");
    }
    assert_eq!(status(tile(&page, &silent)?), Some("Unknown"));
    hub.stop().await
}

#[tokio::test]
async fn what_the_page_cannot_show_yet_is_named_if_it_is_a_device() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    hub.add("light", "Lamp", Some(("on", json!({}))))?;
    for domain in ["vacuum", "update", "button", "lights", "light_2"] {
        hub.add(domain, &format!("Gadget {domain}"), Some(("on", json!({}))))?;
    }
    let mut browser = hub.signed_in("en").await?;
    let page = browser.get("/").await?.body;
    // The lamp, and the place for a danger.
    assert_eq!(page.matches("data-entity=").count(), 2, "{page}");
    // The robot, and nothing that is only a part of something else.
    let says = "<h2>Also at home, but this page cannot show it yet</h2>\
                <p class=\"nothing\"><bdi>Gadget vacuum</bdi></p>";
    assert!(page.contains(says), "{page}");
    assert_eq!(page.matches("Gadget").count(), 1, "{page}");
    // It has its room behind its name.
    let hall = hub.home.areas().create("Hall")?;
    let robot = "vacuum.gadget_vacuum";
    hub.home.entities().set_area(robot, Some(&hall.id))?;
    let page = browser.get("/").await?.body;
    assert!(page.contains("<bdi>Gadget vacuum</bdi> (<bdi>Hall</bdi>)<"));
    hub.stop().await
}

#[tokio::test]
async fn names_and_rooms_are_those_of_the_household() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let on = || Some(("on", json!({})));
    let lamp = hub.add("light", "Tasmota", on())?;
    let plug = hub.add("switch", "Plug 2", on())?;
    let lonely = hub.add("switch", "Fan", on())?;
    let kitchen = hub.home.areas().create("Küche")?;
    hub.home.entities().rename(&lamp, Some("Arbeitslicht"))?;
    hub.home.entities().set_area(&lamp, Some(&kitchen.id))?;
    // In the room of its device, which is what a person has moved.
    let entity = NewEntity {
        platform: "test".to_owned(),
        unique_id: "switch Plug 2".to_owned(),
        domain: "switch".to_owned(),
        name: "Plug 2".to_owned(),
        device: Some(DeviceInfo {
            identifiers: vec![("test".to_owned(), "plug".to_owned())],
            ..DeviceInfo::default()
        }),
    };
    assert_eq!(hub.home.add_entity(entity, None)?, plug);
    let device = hub.home.devices().list().pop().ok_or("no device")?;
    let office = hub.home.areas().create("Büro")?;
    hub.home.devices().set_area(&device.id, Some(&office.id))?;

    let mut browser = hub.signed_in("de").await?;
    let page = browser.get("/").await?.body;
    let headings: Vec<&str> = page
        .split("</h2>")
        .filter_map(|part| part.rsplit_once(" dir=\"auto\">"))
        // A room has a page, and its name leads there.
        .filter_map(|(_, heading)| {
            let of_a_room = heading.strip_suffix("</a>");
            of_a_room.or_else(|| heading.strip_suffix("</span>"))
        })
        .collect();
    assert!(headings.contains(&"Küche"), "{headings:?}");
    assert!(headings.contains(&"Büro"), "{headings:?}");
    assert_eq!(headings.last(), Some(&"Sonstiges"), "{headings:?}");

    let room = |name: &str| {
        let sections = page.split("<section");
        let mut rooms = sections.filter(|section| section.contains("class=\"room\""));
        rooms.find(|section| section.contains(&format!(" dir=\"auto\">{name}</")))
    };
    let has = |name: &str, id: &str| {
        room(name).is_some_and(|room| room.contains(&format!("data-entity=\"{id}\"")))
    };
    assert!(has("Küche", &lamp) && has("Büro", &plug), "{page}");
    assert!(has("Sonstiges", &lonely), "{page}");
    assert!(page.contains("Arbeitslicht") && !page.contains("Tasmota"));
    hub.stop().await
}

/// Two loads of the page show everything in the same places, whatever has
/// happened in between.
#[tokio::test]
async fn nothing_jumps_from_one_load_to_the_next() -> TestResult {
    fn places(page: &str) -> Vec<String> {
        let ids = page.split("<li id=\"").skip(1);
        ids.filter_map(|rest| rest.split('"').next())
            .map(str::to_owned)
            .collect()
    }
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut ids = Vec::new();
    for (number, room) in ["hall", "attic", "bath", "study"].iter().enumerate() {
        let room = hub.home.areas().create(room)?;
        for name in ["d", "a", "c", "b"] {
            let name = format!("{name} {number}");
            let id = hub.add("light", &name, Some(("on", json!({}))))?;
            hub.home.entities().set_area(&id, Some(&room.id))?;
            ids.push(id);
        }
    }
    let mut browser = hub.signed_in("en").await?;
    let before = places(&browser.get("/").await?.body);
    // The rooms are in the order of their ids, and so are the devices in each.
    // Attic, bath, hall and study were made as the second, third, first and
    // fourth.
    let mut expected = Vec::new();
    for (place, number) in [(1, 1), (2, 2), (3, 0), (4, 3)] {
        for name in ["a", "b", "c", "d"] {
            expected.push(format!("room-{place}-light.{name}_{number}"));
        }
    }
    assert!(before.ends_with(&expected), "{before:?}");
    for id in &ids {
        hub.report(id, "off", json!({ "brightness": 3 }))?;
        hub.home.set_available(id, false)?;
    }
    for language in ["en", "tr"] {
        let mut other = hub.signed_in(language).await?;
        assert_eq!(places(&other.get("/").await?.body), before);
    }
    hub.stop().await
}

#[tokio::test]
async fn a_home_without_a_device_says_how_the_first_one_gets_in() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    for (language, lang) in [("tr", Lang::Tr), ("en", Lang::En), ("de", Lang::De)] {
        let mut browser = hub.signed_in(language).await?;
        let page = browser.get("/").await?.body;
        assert!(page.contains(words::FIRST_DEVICE.text(lang)), "{page}");
        // What the settings of the Portal say (support.rs).
        for fact in ["192.0.2.7", "lamps", "lamp-password.txt"] {
            assert!(page.contains(&format!("<bdi>{fact}</bdi>")), "{page}");
        }
    }
    hub.stop().await
}

/// The router came later than the hub, or has given it another address.
#[tokio::test]
async fn a_home_that_has_moved_says_where_the_first_device_finds_it() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.signed_in("en").await?;
    hub.portal.hub_address().is_now("192.0.2.20".to_owned());
    let page = browser.get("/").await?.body;
    assert!(page.contains("<bdi>192.0.2.20</bdi>"), "{page}");
    assert!(!page.contains("192.0.2.7"), "{page}");
    hub.stop().await
}

/// A hub can have several addresses, and the port for the devices can be open on
/// one of them only. The log names the one that a device can use, and so does the
/// page: its reader may have come through a tunnel, where no lamp is. A hub that
/// does not know its address has a name there, which a lamp may not know, and
/// then the address of the reader is better than none.
#[tokio::test]
async fn the_first_device_finds_the_hub_where_the_log_says_it_is() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let browser = hub.signed_in("en").await?;
    let as_typed = browser.head("GET /");
    for (in_the_log, typed, address) in [
        ("192.0.2.7", "192.0.2.50:8123", "192.0.2.7"),
        ("192.0.2.7", "[2001:db8::5]:8123", "192.0.2.7"),
        ("192.0.2.7", "hub.example.org:8123", "192.0.2.7"),
        ("192.0.2.7", "", "192.0.2.7"),
        ("raspberrypi", "192.0.2.50:8123", "192.0.2.50"),
        ("raspberrypi", "192.0.2.50", "192.0.2.50"),
        ("raspberrypi", "[2001:db8::5]:8123", "2001:db8::5"),
        // Another name is no better, and the computer itself is somewhere else
        // for a lamp.
        ("raspberrypi", "hub.example.org:8123", "raspberrypi"),
        ("raspberrypi", "localhost:8123", "raspberrypi"),
        ("raspberrypi", "127.0.0.1:8123", "raspberrypi"),
        ("raspberrypi", "[::1]:8123", "raspberrypi"),
        ("raspberrypi", "0.0.0.0:8123", "raspberrypi"),
        ("raspberrypi", "192.0.2.500", "raspberrypi"),
        ("raspberrypi", "", "raspberrypi"),
    ] {
        hub.portal.hub_address().is_now(in_the_log.to_owned());
        let host = as_typed
            .lines()
            .find(|line| line.starts_with("Host: "))
            .ok_or("no host")?;
        let request = as_typed.replace(host, &format!("Host: {typed}")) + "\r\n";
        let page = browser.clone().ask(&request).await?.body;
        assert!(
            page.contains(&format!("<bdi>{address}</bdi>")),
            "{typed}: {page}"
        );
    }
    hub.stop().await
}

/// "Unknown" alone looks as if something were broken. What has never been heard
/// of since the home was started says so, until it says anything.
#[tokio::test]
async fn a_device_that_was_never_heard_of_says_so() -> TestResult {
    const SAYS: &str = "Nothing heard from it since your home was started.";
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, scene) = (
        hub.add("light", "Lamp", None)?,
        hub.add("scene", "Evening", None)?,
    );
    let probe = hub.add("sensor", "Probe", Some(("unavailable", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    let page = browser.get("/").await?.body;
    for id in [&lamp, &probe] {
        assert!(tile(&page, id)?.contains(SAYS), "{id}: {page}");
    }
    // A scene has nothing to say before it has run.
    let of_the_scene = browser.get(&format!("/device/{scene}")).await?.body;
    assert!(!of_the_scene.contains(SAYS), "{of_the_scene}");
    // An open page hears the same.
    let mut stream = hub.client().await?;
    let request = browser.head("GET /events") + "\r\n";
    stream.send(request).await?;
    stream.head().await?;
    stream.part().await?;
    hub.report(&lamp, "unavailable", json!({}))?;
    let event = stream.part().await?.unwrap_or_default();
    assert!(event.contains(&lamp) && event.contains(SAYS), "{event}");
    assert!(
        browser
            .get(&format!("/device/{lamp}"))
            .await?
            .body
            .contains(SAYS)
    );
    hub.report(&lamp, "on", json!({}))?;
    hub.report(&probe, "3", json!({}))?;
    assert!(!browser.get("/").await?.body.contains(SAYS));
    // This one was there, so it is another matter.
    hub.report(&lamp, "unavailable", json!({}))?;
    let page = browser.get("/").await?.body;
    assert!(tile(&page, &lamp)?.contains("Not responding"), "{page}");
    assert!(!page.contains(SAYS), "{page}");
    hub.stop().await
}
