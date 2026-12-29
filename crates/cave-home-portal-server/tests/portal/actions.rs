// SPDX-License-Identifier: Apache-2.0
//! The buttons of the tiles: what a device is asked for, and what a person
//! reads when that was not possible.

use crate::client::{Answer, Browser};
use crate::serving::has_headers;
use crate::support::{Does, Hub, Scratch, TestError, TestResult, within};
use cave_home_automation::SupportsResponse;
use cave_home_automation::service::service_handler;
use cave_home_hub::command::{Cover, Lock};
use cave_home_hub::{Command, ControlError};
use cave_home_portal::label::Lang;
use cave_home_portal::page::Problem;
use cave_home_portal::serving::PAGE_HEADERS;
use cave_home_portal::words::{self, Words};
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use tokio::sync::mpsc::error::TryRecvError;

const ON: Command = Command::ON;

static OUT_OF_REACH: ControlError = ControlError::Unreachable(String::new());
static NOT_SUPPORTED: ControlError = ControlError::NotSupported;

/// What a device says that has its own reason.
static BLOCKED: LazyLock<ControlError> =
    LazyLock::new(|| ControlError::Unsuitable("the motor is\nblocked".to_owned()));

/// Press the button that asks for `action` on the tile of `entity`, on a page
/// that was loaded just now.
async fn press(browser: &mut Browser, entity: &str, action: &str) -> Result<Answer, TestError> {
    let token = browser.get("/").await?.token()?;
    press_with(browser, entity, action, &token).await
}

/// The same with the `token` of a page of before. Whoever is asked first has
/// said yes.
async fn press_with(
    browser: &mut Browser,
    entity: &str,
    action: &str,
    token: &str,
) -> Result<Answer, TestError> {
    let fields = [
        ("entity", entity),
        ("action", action),
        ("sure", "yes"),
        ("token", token),
    ];
    browser.post("/action", &fields).await
}

/// What a person notices of `problem`.
pub const fn what(problem: Problem) -> Words {
    match problem {
        Problem::NoPage => words::NO_PAGE,
        Problem::OldPage => words::OLD_PAGE,
        Problem::NoDevice => words::NO_DEVICE,
        Problem::SilentDevice => words::SILENT_DEVICE,
        Problem::NotAll => words::NOT_ALL,
        Problem::NotPossible => words::NOT_POSSIBLE,
        Problem::NotDone => words::NOT_DONE,
        Problem::NotPressed => words::NOT_PRESSED,
        Problem::WrongCode => words::WRONG_CODE,
        Problem::TooManyCodes => words::NO_CODE_NOW,
        Problem::TooManyCodesForTheAlarm => words::ALARM_NO_CODE_NOW,
        Problem::AskFirst => words::ASK_FIRST,
        Problem::NoRoom => words::GONE_ROOM,
        Problem::RoomExists => words::ROOM_EXISTS,
        Problem::RoomWithoutName => words::ROOM_NEEDS_A_NAME,
        Problem::Hub => words::HUB_PROBLEM,
    }
}

/// `answer` must be the page about `problem`, in English.
fn is_about(answer: &Answer, problem: Problem) {
    let says = what(problem).text(Lang::En);
    assert_eq!(answer.status, problem.status(), "{answer:?}");
    assert!(answer.body.contains(says), "{answer:?}");
    has_headers(answer, PAGE_HEADERS);
}

#[tokio::test]
async fn a_button_asks_the_device_and_leads_back_home() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut lamp_asked) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    let (fan, mut fan_asked) = hub.add_switched("switch", "Fan", "on", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;

    let answer = press(&mut browser, &lamp, "turn_on").await?;
    assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    // The device has been asked by the time the answer is there.
    assert_eq!(lamp_asked.try_recv(), Ok(ON));
    assert!(hub.home.states().is_state(&lamp, "on"));

    for (id, action) in [(&lamp, "turn_off"), (&fan, "turn_off"), (&fan, "turn_on")] {
        let answer = press(&mut browser, id, action).await?;
        assert_eq!(answer.leads_to(), Some("/"), "{id} {action}: {answer:?}");
    }
    assert_eq!(lamp_asked.try_recv(), Ok(Command::OFF));
    assert_eq!(fan_asked.try_recv(), Ok(Command::OFF));
    assert_eq!(fan_asked.try_recv(), Ok(ON));
    for asked in [&mut lamp_asked, &mut fan_asked] {
        assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    }
    hub.stop().await
}

/// A part of the home that comes later brings a service of its own. The names
/// are those of Home Assistant.
#[tokio::test]
async fn every_button_is_a_service_of_the_home() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let rows = [
        ("cover", "closed", "open", "open_cover"),
        ("cover", "open", "close", "close_cover"),
        ("lock", "unlocked", "lock", "lock"),
        ("lock", "locked", "unlock", "unlock"),
        ("scene", "unknown", "run", "turn_on"),
        ("fan", "off", "turn_on", "turn_on"),
        ("fan", "on", "turn_off", "turn_off"),
        ("media_player", "off", "turn_on", "turn_on"),
        ("media_player", "playing", "turn_off", "turn_off"),
        ("media_player", "playing", "pause", "media_pause"),
        ("media_player", "paused", "play", "media_play"),
    ];
    // A fan and a player say that they can be switched, or that it can play and
    // wait. The others need not.
    let says = |domain, action| match (domain, action) {
        ("fan", _) => json!({ "supported_features": 48 }),
        ("media_player", "play" | "pause") => json!({ "supported_features": 16385 }),
        ("media_player", _) => json!({ "supported_features": 384 }),
        _ => json!({}),
    };
    let mut browser = hub.signed_in("en").await?;
    for (number, (domain, state, action, service)) in rows.into_iter().enumerate() {
        let noted = calls.clone();
        let handler = service_handler(move |call| {
            let call = (call.domain, call.service, call.data);
            noted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(call);
            async { Ok(None) }
        });
        let services = hub.home.services();
        services.register(domain, service, handler, None, SupportsResponse::None);
        let name = format!("Thing {number}");
        let id = hub.add(domain, &name, Some((state, says(domain, action))))?;
        let answer = press(&mut browser, &id, action).await?;
        assert_eq!(answer.leads_to(), Some("/"), "{domain} {action}");
        let called = std::mem::take(&mut *calls.lock().unwrap_or_else(PoisonError::into_inner));
        let data: Value = json!({ "entity_id": id });
        assert_eq!(called, [(domain.to_owned(), service.to_owned(), data)]);
    }
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_is_not_there_has_a_page_that_says_so() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    // One that the page has no tile for.
    let (robot, mut robot_asked) = hub.add_switched("vacuum", "Robot", "off", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    // What a service would take for several devices is no device.
    let several = format!("{lamp},{lamp}");
    for id in ["light.gone", "all", "none", "", "light.", &several, &robot] {
        let answer = press(&mut browser, id, "turn_on").await?;
        is_about(&answer, Problem::NoDevice);
    }
    let token = browser.get("/").await?.token()?;
    let fields = [("action", "turn_on"), ("token", &*token)];
    is_about(&browser.post("/action", &fields).await?, Problem::NoDevice);
    for asked in [&mut asked, &mut robot_asked] {
        assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    }
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_does_not_answer_has_a_page_that_says_so() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (gone, _) = hub.add_switched("light", "Gone", "off", Does::Nothing(&OUT_OF_REACH))?;
    let (away, mut asked) = hub.add_switched("light", "Away", "off", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    // It was there when the page was loaded.
    hub.home.set_available(&away, false)?;
    for id in [&gone, &away] {
        let answer = press_with(&mut browser, id, "turn_on", &token).await?;
        is_about(&answer, Problem::SilentDevice);
    }
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    hub.stop().await
}

/// Many a thing on KNX has said nothing when the home starts. Whoever wants the
/// light can have it, and whoever wants the gate closed.
#[tokio::test]
async fn a_device_that_has_not_said_how_it_is_is_asked() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.signed_in("en").await?;
    let (lock, unlock) = (
        Command::Lock(Lock::Lock, None),
        Command::Lock(Lock::Unlock, None),
    );
    let cover = Command::Cover;
    for (domain, action, command) in [
        ("light", "turn_on", ON),
        ("light", "turn_off", Command::OFF),
        ("switch", "turn_on", ON),
        ("switch", "turn_off", Command::OFF),
        ("cover", "open", cover(Cover::Open)),
        ("cover", "close", cover(Cover::Close)),
        ("lock", "lock", lock),
        ("lock", "unlock", unlock),
    ] {
        let (id, mut asked) =
            hub.add_switched(domain, &format!("New {action}"), "unknown", Does::AsAsked)?;
        for page in ["/action", &format!("/device/{id}")] {
            hub.report(&id, "unknown", json!({}))?;
            let token = browser.get("/").await?.token()?;
            let fields = [
                ("entity", &*id),
                ("action", action),
                ("sure", "yes"),
                ("token", &*token),
            ];
            let answer = browser.post(page, &fields).await?;
            assert_eq!(answer.status, 303, "{page} {id} {action}: {answer:?}");
            assert_eq!(asked.try_recv().as_ref(), Ok(&command), "{page} {id}");
        }
    }
    hub.stop().await
}

/// Nothing is wrong with the hub, and to restart it would change nothing.
#[tokio::test]
async fn what_a_device_cannot_do_has_a_page_that_says_so() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (odd, _) = hub.add_switched("switch", "Odd", "off", Does::Nothing(&NOT_SUPPORTED))?;
    let (stuck, _) = hub.add_switched("cover", "Stuck", "closed", Does::Nothing(&BLOCKED))?;
    // Nothing in the home leads to this door.
    let door = hub.add("lock", "Door", Some(("locked", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    for (id, action) in [(&odd, "turn_on"), (&stuck, "open"), (&door, "unlock")] {
        let answer = press(&mut browser, id, action).await?;
        is_about(&answer, Problem::NotPossible);
        assert!(!answer.body.contains("restart"), "{answer:?}");
    }
    hub.stop().await
}

#[tokio::test]
async fn what_the_hub_cannot_do_has_a_page_that_says_so() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    // The home stops before its page does.
    within(hub.home.stop()).await??;
    let answer = press_with(&mut browser, &lamp, "turn_on", &token).await?;
    is_about(&answer, Problem::Hub);
    assert!(asked.try_recv().is_err());
    hub.stop().await
}

/// The page says what helps whoever has pressed the button. Whoever looks after
/// the hub finds the reason in its log, once for a finger that goes on.
#[tokio::test]
async fn the_log_says_why_a_device_was_not_asked() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, _) = hub.add_switched("light", "Lamp", "on", Does::Nothing(&OUT_OF_REACH))?;
    let (odd, _) = hub.add_switched("switch", "Odd", "off", Does::Nothing(&NOT_SUPPORTED))?;
    let (stuck, _) = hub.add_switched("cover", "Stuck", "closed", Does::Nothing(&BLOCKED))?;
    let (fine, _) = hub.add_switched("light", "Fine", "off", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let before = hub.lines.all().len();
    for (id, action) in [
        (&fine, "turn_on"),
        (&odd, "turn_on"),
        (&odd, "turn_on"),
        (&stuck, "open"),
        (&lamp, "turn_off"),
        // Only an old page has these. There is nothing to repair.
        (&fine, "unlock"),
        (&"light.none".to_owned(), "turn_on"),
    ] {
        press(&mut browser, id, action).await?;
    }
    let token = browser.get("/").await?.token()?;
    let fields = [("action", "lights_off"), ("token", &*token)];
    let answer = browser.post("/action", &fields).await?;
    is_about(&answer, Problem::NotAll);
    let says = |what: &str| format!("a button on the page of your home did not work: {what}");
    // It is the same line for the lamp and for all lights.
    assert_eq!(
        hub.lines.all().split_off(before),
        [
            says("switch.odd: the device cannot do that"),
            says("cover.stuck: the motor is blocked"),
            says("light.lamp: the device cannot be reached"),
        ]
    );
    hub.stop().await
}

#[tokio::test]
async fn a_button_that_the_tile_does_not_have_does_nothing() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    let sensor = hub.add("sensor", "Rain", Some(("3", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    for (id, action) in [
        (&lamp, "toggle"),
        (&lamp, "TURN_ON"),
        (&lamp, ""),
        (&lamp, "unlock"),
        (&lamp, "open"),
        (&lamp, "run"),
        (&sensor, "turn_on"),
    ] {
        let answer = press(&mut browser, id, action).await?;
        is_about(&answer, Problem::OldPage);
    }
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    hub.stop().await
}

/// The gate has said that it can only be opened. The button to close it is on
/// no page, and whoever comes too late to open it finds it open.
#[tokio::test]
async fn a_button_that_the_device_cannot_do_is_not_there() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (gate, mut gate_asked) = hub.add_switched("cover", "Gate", "open", Does::AsAsked)?;
    let (radio, mut radio_asked) =
        hub.add_switched("media_player", "Radio", "playing", Does::AsAsked)?;
    hub.report(&gate, "open", json!({ "supported_features": 1 }))?;
    hub.report(&radio, "playing", json!({ "supported_features": 128 }))?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    for (id, action) in [(&gate, "close"), (&radio, "turn_off")] {
        let answer = press_with(&mut browser, id, action, &token).await?;
        is_about(&answer, Problem::OldPage);
    }
    for (id, action) in [(&gate, "open"), (&radio, "turn_on")] {
        let answer = press_with(&mut browser, id, action, &token).await?;
        assert_eq!(answer.leads_to(), Some("/"), "{id} {action}: {answer:?}");
    }
    for asked in [&mut gate_asked, &mut radio_asked] {
        assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    }
    hub.stop().await
}

/// Two people press the same button, or one of them twice: whoever comes
/// second finds everything as they wanted it.
#[tokio::test]
async fn a_device_that_is_as_wanted_already_is_not_asked_again() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    for _ in 0..2 {
        let answer = press_with(&mut browser, &lamp, "turn_on", &token).await?;
        assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    }
    assert_eq!(asked.try_recv(), Ok(ON));
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    assert!(hub.home.states().is_state(&lamp, "on"));
    hub.stop().await
}

/// A bolt takes a second or two. Whoever presses again meanwhile, on a page
/// that does not follow, sees the home and no problem.
#[tokio::test]
async fn what_is_under_way_already_is_not_asked_for_again() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    hub.add("switch", "Fan", Some(("on", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    for (domain, state, action) in [
        ("lock", "locking", "lock"),
        ("lock", "unlocking", "unlock"),
        ("lock", "opening", "unlock"),
        ("cover", "opening", "open"),
        ("cover", "closing", "close"),
    ] {
        // No part of the home has a service for them, so to ask for one would
        // be a problem of the hub.
        let id = hub.add(domain, &format!("Thing {state}"), Some((state, json!({}))))?;
        let answer = press_with(&mut browser, &id, action, &token).await?;
        assert_eq!(answer.leads_to(), Some("/"), "{id} {action}: {answer:?}");
    }
    hub.stop().await
}

#[tokio::test]
async fn a_button_needs_the_token_of_its_reader() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    let mut other = hub.signed_in("en").await?;
    let of_the_other = other.get("/").await?.token()?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    let mut nearly = token.clone();
    let last = if nearly.ends_with('0') { "1" } else { "0" };
    nearly.replace_range(63.., last);
    let cookie = browser.cookies.values().next().ok_or("no cookie")?.clone();
    for wrong in ["", &of_the_other, &nearly, &token[..63], &cookie] {
        let answer = press_with(&mut browser, &lamp, "turn_on", wrong).await?;
        is_about(&answer, Problem::OldPage);
    }
    let fields = [("entity", &*lamp), ("action", "turn_on")];
    is_about(&browser.post("/action", &fields).await?, Problem::OldPage);

    // A second cookie of the same name, which another program on this computer
    // can set, brings no token that counts.
    let mut visitor = hub.browser("en");
    let of_a_visitor = visitor.get("/sign-in").await?.token()?;
    let second = visitor.cookies.values().next().ok_or("no cookie")?;
    let origin = format!("http://{}", hub.address);
    let fields = [
        ("entity", &*lamp),
        ("action", "turn_on"),
        ("token", &*of_a_visitor),
    ];
    let request = browser.form("/action", &origin, &fields).replacen(
        "Cookie: ",
        &format!("Cookie: cave-home-session={second}; "),
        1,
    );
    is_about(&browser.ask(&request).await?, Problem::OldPage);
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    hub.stop().await
}

#[tokio::test]
async fn a_button_on_another_page_does_nothing() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    let fields = [
        ("entity", &*lamp),
        ("action", "turn_on"),
        ("token", &*token),
    ];
    for origin in ["http://example.com", "null", "http://127.0.0.1:1"] {
        let request = browser.form("/action", origin, &fields);
        is_about(&browser.ask(&request).await?, Problem::OldPage);
    }
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    hub.stop().await
}

/// A form of the largest size there can be is read, and with one byte more it
/// is not. The connection of one that is far too large is not simply cut off:
/// the browser hears the answer.
#[tokio::test]
async fn a_form_has_a_largest_size() -> TestResult {
    // Enough for the names of 250 covers in a question.
    const LARGEST: usize = 16 * 1024;
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    let origin = format!("http://{}", hub.address);
    let with_size = |size: usize| {
        let fields = [
            ("entity", &*lamp),
            ("action", "turn_on"),
            ("token", &*token),
        ];
        let empty = browser.form("/action", &origin, &fields);
        let body = empty.len() - empty.find("\r\n\r\n").unwrap_or_default() - 4;
        let padding = "x".repeat(size - body - "&more=".len());
        let fields = [fields[0], fields[1], fields[2], ("more", &*padding)];
        let form = browser.form("/action", &origin, &fields);
        assert!(form.contains(&format!("Content-Length: {size}\r\n")));
        let mut browser = browser.clone();
        async move { within(browser.ask(&form)).await? }
    };
    for too_large in [LARGEST + 1, 20 * LARGEST, 4 << 20] {
        is_about(&with_size(too_large).await?, Problem::OldPage);
    }
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    let answer = with_size(LARGEST).await?;
    assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    assert_eq!(asked.try_recv(), Ok(ON));
    hub.stop().await
}

/// A form that comes in parts has no size in its head, and the same limit.
#[tokio::test]
async fn a_form_in_parts_has_the_same_largest_size() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    for (padding, status) in [(16_000, 303), (16 * 1024, 403)] {
        let body = format!("entity={lamp}&action=turn_on&token={token}&more=");
        let request = format!(
            "{}Content-Type: application/x-www-form-urlencoded\r\nTransfer-Encoding: \
             chunked\r\n\r\n{:x}\r\n{body}\r\n{padding:x}\r\n{}\r\n0\r\n\r\n",
            browser.head("POST /action"),
            body.len(),
            "x".repeat(padding)
        );
        assert_eq!(browser.ask(&request).await?.status, status, "{padding}");
    }
    assert_eq!(asked.try_recv(), Ok(ON));
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    hub.stop().await
}

#[tokio::test]
async fn only_a_form_of_the_usual_type_is_read() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (lamp, mut asked) = hub.add_switched("light", "Lamp", "off", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    let origin = format!("http://{}", hub.address);
    let fields = [
        ("entity", &*lamp),
        ("action", "turn_on"),
        ("token", &*token),
    ];
    let form = browser.form("/action", &origin, &fields);
    let usual = "Content-Type: application/x-www-form-urlencoded\r\n";
    for other in [
        "",
        "Content-Type: text/plain\r\n",
        "Content-Type: multipart/form-data; boundary=x\r\n",
        "Content-Type: application/json\r\n",
    ] {
        let request = form.replacen(usual, other, 1);
        is_about(&browser.ask(&request).await?, Problem::OldPage);
    }
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    // The script of the page adds the encoding.
    let with_encoding = "content-type: application/x-www-form-urlencoded;charset=UTF-8\r\n";
    let request = form.replacen(usual, with_encoding, 1);
    assert_eq!(browser.ask(&request).await?.leads_to(), Some("/"));
    assert_eq!(asked.try_recv(), Ok(ON));
    hub.stop().await
}
