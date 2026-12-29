// SPDX-License-Identifier: Apache-2.0
//! The page of one device: what it shows, what can be set on it, and what it
//! hears while it is open.

use crate::client::{Answer, Browser, Client};
use crate::serving::has_headers;
use crate::support::{Does, Hub, Scratch, TestError, TestResult};
use cave_home_hub::command::{
    Climate, Color, Cover, Fan, HvacMode, MediaPlayer, Percent, Temperature, TurnOn,
};
use cave_home_hub::{Command, ControlError, DeviceInfo, NewEntity};
use cave_home_portal::label::Lang;
use cave_home_portal::live::{HOME_CHANGED, STILL_THERE};
use cave_home_portal::page::Problem;
use cave_home_portal::serving::PAGE_HEADERS;
use cave_home_portal::words::{self, Words};
use serde_json::{Value, json};
use std::num::NonZeroU8;
use time::OffsetDateTime;
use tokio::sync::mpsc::error::TryRecvError;

pub static OUT_OF_REACH: ControlError = ControlError::Unreachable(String::new());

/// Set something on the page of `id` that was loaded just now.
async fn set(
    browser: &mut Browser,
    id: &str,
    word: &str,
    value: &str,
) -> Result<Answer, TestError> {
    let page = format!("/device/{id}");
    // The one page that has a form whatever is in the home.
    let token = browser.get("/sign-out").await?.token()?;
    let fields = [
        ("entity", id),
        ("action", word),
        ("value", value),
        ("token", &*token),
    ];
    browser.post(&page, &fields).await
}

/// `answer` must be the page about a problem that says `words` in English.
pub fn is_about(answer: &Answer, problem: Problem, words: Words) {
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
    let id = hub.add("light", "Lamp <1>", Some(("off", lamp.clone())))?;
    hub.report(&id, "on", lamp)?;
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

/// What a page or a part of one says about the last change.
fn last_change(html: &str) -> Option<String> {
    let (_, line) = html.split_once("Last change: ")?;
    line.split_once('<').map(|(time, _)| time.to_owned())
}

/// After a start every device says how it is, and one that has power again does
/// so as well. Nobody has changed anything then, and the page does not say that
/// somebody has.
#[tokio::test]
async fn a_page_says_since_when_only_after_a_change() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let id = hub.add("light", "Lamp", None)?;
    let page = format!("/device/{id}");
    let mut browser = hub.signed_in("en").await?;
    let report = |state: &str| -> TestResult {
        let is_there = state != "unavailable";
        hub.home.set_available(&id, is_there)?;
        if is_there {
            hub.report(&id, state, json!({}))?;
        }
        Ok(())
    };
    for state in ["on", "unavailable", "on", "unknown", "on"] {
        report(state)?;
        let page = browser.get(&page).await?.body;
        assert_eq!(last_change(&page), None, "{state}");
    }
    let mut stream = listen(&hub, &browser, &id).await?;
    let times = |times: [OffsetDateTime; 2]| {
        times.map(|time| format!("{}:{:02}", time.hour(), time.minute()))
    };
    let before = hub.home.clock().now();
    report("off")?;
    let now = times([before, hub.home.clock().now()]);
    let since = last_change(&browser.get(&page).await?.body);
    assert!(
        since.as_ref().is_some_and(|since| now.contains(since)),
        "{since:?}"
    );
    // A page that is open hears it as well.
    assert_eq!(last_change(&next_change(&mut stream).await?.1), since);
    // It keeps its time while it does not answer, and after that.
    for state in ["unavailable", "off"] {
        report(state)?;
        assert_eq!(
            last_change(&browser.get(&page).await?.body),
            since,
            "{state}"
        );
    }
    hub.stop().await
}

/// What the page of a device sends arrives there as it is meant, and the browser
/// is back on the page. A case is what the device says about itself, a word and
/// a value of its page, and the command for them, if there is anything to do.
async fn arrives<'a>(
    kind: &str,
    state: &str,
    cases: impl IntoIterator<Item = (&'a Value, &'a str, &'a str, Option<Command>)>,
) -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (id, mut asked) = hub.add_switched(kind, "Device", state, Does::AsAsked)?;
    let page = format!("/device/{id}");
    let mut browser = hub.signed_in("en").await?;
    for (says, word, value, command) in cases {
        hub.report(&id, state, says.clone())?;
        let answer = set(&mut browser, &id, word, value).await?;
        assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
        assert_eq!(answer.header("cache-control"), Some("no-store"));
        if let Some(command) = command {
            assert_eq!(asked.try_recv(), Ok(command), "{word} {value}");
        }
        assert_eq!(asked.try_recv(), Err(TryRecvError::Empty), "{word}");
    }
    hub.stop().await
}

#[tokio::test]
async fn what_is_set_on_the_page_of_a_lamp_arrives_there() -> TestResult {
    let all = json!({
        "supported_color_modes": ["color_temp", "hs"],
        "supported_features": 4,
        "min_color_temp_kelvin": 2000,
        "max_color_temp_kelvin": 6250,
        "effect_list": ["Fire"],
        "brightness": 204,
    });
    let white = json!({ "supported_color_modes": ["hs", "white"], "brightness": 204 });
    let on = |brightness, color, effect: Option<&str>| {
        Some(Command::TurnOn(TurnOn {
            brightness: NonZeroU8::new(brightness),
            color,
            effect: effect.map(str::to_owned),
            ..TurnOn::default()
        }))
    };
    let dimmed = |brightness| on(brightness, None, None);
    let coloured = |color| on(0, Some(color), None);
    let blue = Color::Hs(240.0, 100.0);
    let red = Color::Hs(0.0, 100.0);
    let cases = [
        (&all, "brightness", "40", dimmed(102)),
        (&all, "brightness", "1", dimmed(3)),
        (&all, "white", "0", coloured(Color::Kelvin(2000))),
        (&all, "white", "100", coloured(Color::Kelvin(6250))),
        (&all, "colour", "#0000ff", coloured(blue)),
        (&all, "effect", "Fire", on(0, None, Some("Fire"))),
        (&all, "turn_off", "", Some(Command::OFF)),
        // The white lamp, and not a white made of the coloured ones.
        (
            &white,
            "colour",
            "#ffffff",
            on(204, Some(Color::White), None),
        ),
        (&white, "colour", "#ff0000", coloured(red)),
    ];
    arrives("light", "on", cases).await
}

#[tokio::test]
async fn what_is_set_on_the_page_of_a_blind_arrives_there() -> TestResult {
    let half = Percent::new(50).ok_or("no percent")?;
    let class = "blind";
    let slats =
        json!({ "device_class": class, "current_position": 40, "current_tilt_position": 40 });
    let open = json!({ "device_class": class, "current_position": 100 });
    let somewhere = json!({ "device_class": class });
    let level = json!({
        "device_class": class,
        "current_tilt_position": 50,
        "open_tilt_position": 50,
        "closed_tilt_positions": [0, 100],
    });
    let turned = json!({
        "device_class": class,
        "current_tilt_position": 100,
        "open_tilt_position": 50,
        "closed_tilt_positions": [0, 100],
    });
    let to = |cover| Some(Command::Cover(cover));
    let cases = [
        (&slats, "open", "", to(Cover::Open)),
        (&slats, "stop", "", to(Cover::Stop)),
        (&slats, "close", "", to(Cover::Close)),
        (&slats, "position", "50", to(Cover::Position(half))),
        (&slats, "open_slats", "", to(Cover::OpenTilt)),
        (&slats, "stop_slats", "", to(Cover::StopTilt)),
        (&slats, "close_slats", "", to(Cover::CloseTilt)),
        (&slats, "slats", "50", to(Cover::TiltPosition(half))),
        // It is as far open as it gets.
        (&open, "open", "", None),
        // Nobody knows how far this one is.
        (&somewhere, "open", "", to(Cover::Open)),
        // Slats that are level in the middle, and closed on both sides.
        (&level, "open_slats", "", None),
        (&level, "close_slats", "", to(Cover::CloseTilt)),
        (&turned, "open_slats", "", to(Cover::OpenTilt)),
        (&turned, "close_slats", "", None),
    ];
    arrives("cover", "open", cases).await
}

#[tokio::test]
async fn what_is_set_on_the_page_of_a_thermostat_arrives_there() -> TestResult {
    let one = json!({
        "supported_features": 25,
        "current_temperature": 20.5,
        "temperature": 21,
        "hvac_modes": ["heat", "off"],
        "preset_modes": ["eco", "none"],
        "fan_modes": ["low", "Ding"],
    });
    let two = json!({
        "supported_features": 2,
        "target_temp_low": 19,
        "target_temp_high": 24.5,
    });
    let warm = |to| Climate::Temperature { to, mode: None };
    let cases = [
        (&one, "temperature", "21.5", warm(Temperature::To(21.5))),
        (&one, "mode", "off", Climate::Mode(HvacMode::Off)),
        (&one, "programme", "eco", Climate::Preset("eco".to_owned())),
        (
            &one,
            "fan_speed",
            "Ding",
            Climate::FanMode("Ding".to_owned()),
        ),
        // The other one stays where it is.
        (&two, "low", "20", warm(Temperature::Between(20.0, 24.5))),
        (&two, "high", "24", warm(Temperature::Between(19.0, 24.0))),
    ];
    let cases = cases.each_ref().map(|(says, word, value, climate)| {
        let command = Command::Climate(climate.clone());
        (*says, *word, *value, Some(command))
    });
    arrives("climate", "heat", cases).await
}

#[tokio::test]
async fn what_is_set_on_the_page_of_a_fan_arrives_there() -> TestResult {
    let few = json!({
        "supported_features": 57,
        "percentage": 33,
        "percentage_step": 33.333_333_333_333_336,
        "preset_modes": ["auto", "sleep"],
    });
    let many = json!({ "supported_features": 1, "percentage": 40 });
    let to = |fan| Some(Command::Fan(fan));
    let speed = |percent| Ok::<_, TestError>(Fan::Speed(Percent::new(percent).ok_or("none")?));
    let cases = [
        (&few, "speed", "66", to(speed(66)?)),
        (&few, "speed", "100", to(speed(100)?)),
        (
            &few,
            "programme",
            "sleep",
            to(Fan::Preset("sleep".to_owned())),
        ),
        (&few, "turn_off", "", to(Fan::Off)),
        (&many, "speed", "50", to(speed(50)?)),
    ];
    arrives("fan", "on", cases).await
}

#[tokio::test]
async fn what_is_set_on_the_page_of_a_player_arrives_there() -> TestResult {
    let all = json!({
        "supported_features": 23997,
        "volume_level": 0.4,
        "source": "TV",
        "source_list": ["TV", "Radio"],
    });
    let mut silent = all.clone();
    silent["is_volume_muted"] = json!(true);
    // It only goes by steps, like its remote control, and cannot wait.
    let steps = json!({ "supported_features": 1024 + 4096 });
    let to = |player| Some(Command::MediaPlayer(player));
    let cases = [
        (&all, "previous", "", to(MediaPlayer::Previous)),
        (&all, "pause", "", to(MediaPlayer::Pause)),
        (&all, "next", "", to(MediaPlayer::Next)),
        (&all, "volume", "35", to(MediaPlayer::Volume(0.35))),
        (&all, "volume", "0", to(MediaPlayer::Volume(0.0))),
        (&all, "mute", "", to(MediaPlayer::Mute(true))),
        (&all, "unmute", "", None),
        (&silent, "unmute", "", to(MediaPlayer::Mute(false))),
        (&silent, "mute", "", None),
        (
            &all,
            "source",
            "Radio",
            to(MediaPlayer::Source("Radio".to_owned())),
        ),
        (&all, "turn_off", "", to(MediaPlayer::Off)),
        // It plays already.
        (&all, "play", "", None),
        (&steps, "stop", "", to(MediaPlayer::Stop)),
        (&steps, "louder", "", to(MediaPlayer::VolumeUp)),
        (&steps, "quieter", "", to(MediaPlayer::VolumeDown)),
    ];
    arrives("media_player", "playing", cases).await
}

/// Somebody sets both temperatures one after the other, and the device takes its
/// time to say what it has heard of the first one.
#[tokio::test]
async fn the_second_of_two_temperatures_leaves_the_first_as_it_is_wanted() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (id, mut asked) = hub.add_switched("climate", "Device", "heat_cool", Does::Silently)?;
    let says = json!({
        "supported_features": 2,
        "target_temp_low": 19,
        "target_temp_high": 24.5,
        "min_temp": 16,
        "max_temp": 30,
    });
    hub.report(&id, "heat_cool", says)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    for (word, value, other, low, high) in [
        ("low", "20", "26", 20.0, 26.0),
        ("high", "24", "17.5", 17.5, 24.0),
        // The page knows nothing of the other one, or something that cannot be.
        ("low", "20", "", 20.0, 24.5),
        ("low", "20", "warm", 20.0, 24.5),
        ("low", "20", "19.5", 20.0, 24.5),
        ("low", "20", "30.5", 20.0, 24.5),
        ("high", "24", "15.5", 19.0, 24.0),
        ("high", "24", "24.5", 19.0, 24.0),
    ] {
        let fields = [
            ("entity", &*id),
            ("action", word),
            ("value", value),
            ("other", other),
            ("token", &*token),
        ];
        let answer = browser.post(&format!("/device/{id}"), &fields).await?;
        assert_eq!(answer.status, 303, "{word} {other}: {answer:?}");
        let to = Temperature::Between(low, high);
        let warm = Command::Climate(Climate::Temperature { to, mode: None });
        assert_eq!(asked.try_recv(), Ok(warm), "{word} {other}");
    }
    hub.stop().await
}

#[tokio::test]
async fn what_the_page_does_not_offer_is_not_done() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut lamp_asked) = hub.add_switched("light", "Lamp", "on", Does::AsAsked)?;
    let (door, mut door_asked) = hub.add_switched("cover", "Door", "closed", Does::AsAsked)?;
    let (gone, _) = hub.add_switched("light", "Gone", "on", Does::Nothing(&OUT_OF_REACH))?;
    let (heater, mut heater_asked) =
        hub.add_switched("climate", "Heater", "heat", Does::AsAsked)?;
    let warm = json!({ "supported_features": 1, "temperature": 21, "min_temp": 16 });
    hub.report(&heater, "heat", warm)?;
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
        (&heater, "temperature", "15.5"),
        (&heater, "temperature", "35.5"),
        (&heater, "temperature", "21,5"),
        (&heater, "temperature", "2e1"),
        (&heater, "temperature", "nan"),
        (&heater, "temperature", ""),
        (&heater, "low", "20"),
        (&heater, "mode", "off"),
        (&heater, "programme", "eco"),
        (&heater, "turn_off", ""),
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
    for asked in [&mut lamp_asked, &mut door_asked, &mut heater_asked] {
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
pub async fn listen(hub: &Hub, browser: &Browser, id: &str) -> Result<Client, TestError> {
    let mut client = hub.client().await?;
    let request = browser.head(&format!("GET /events?page=/device/{id}")) + "\r\n";
    client.send(request).await?;
    assert_eq!(client.head().await?.status, 200);
    assert_eq!(client.part().await?.as_deref(), Some(STILL_THERE));
    Ok(client)
}

/// The next event, which must be about a device: its id and what is new.
pub async fn next_change(stream: &mut Client) -> Result<(String, String), TestError> {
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
pub fn part_of(device: &str, domain: &str, name: &str) -> NewEntity {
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
