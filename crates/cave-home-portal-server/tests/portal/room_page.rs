// SPDX-License-Identifier: Apache-2.0
//! The page of a room, and what is done to everything of one kind at once.

use crate::client::{Answer, Browser, Client};
use crate::device_page::{OUT_OF_REACH, is_about, next_change};
use crate::serving::has_headers;
use crate::support::{Does, Hub, Scratch, TestError, TestResult};
use cave_home_hub::Command;
use cave_home_hub::command::Cover;
use cave_home_portal::live::{HOME_CHANGED, STILL_THERE};
use cave_home_portal::page::Problem;
use cave_home_portal::serving::PAGE_HEADERS;
use cave_home_portal::words;
use serde_json::json;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::mpsc::error::TryRecvError;

/// Make the room `name` for these devices. Returns its id.
fn furnish(hub: &Hub, name: &str, devices: &[&str]) -> Result<String, TestError> {
    let room = hub.home.areas().create(name)?;
    for id in devices {
        hub.home.entities().set_area(id, Some(&room.id))?;
    }
    Ok(room.id)
}

/// Press the button for everything that `word` is about, on the page at
/// `address`.
async fn press(browser: &mut Browser, address: &str, word: &str) -> Result<Answer, TestError> {
    let token = browser.get("/").await?.token()?;
    browser
        .post(address, &[("action", word), ("token", &*token)])
        .await
}

/// Everything a device has been asked for since the last look.
fn asked(device: &mut UnboundedReceiver<Command>) -> Vec<Command> {
    std::iter::from_fn(|| device.try_recv().ok()).collect()
}

#[tokio::test]
async fn a_room_has_a_page_and_hears_of_what_is_in_it() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Worktop", Some(("off", json!({}))))?;
    let plug = hub.add("switch", "Kettle", Some(("off", json!({}))))?;
    let hall = hub.add("light", "Hall lamp", Some(("off", json!({}))))?;
    let kitchen = furnish(&hub, "Kitchen", &[&lamp, &plug])?;
    furnish(&hub, "Hall", &[&hall])?;
    let address = format!("/room/{kitchen}");
    let events = format!("/events?page={address}");

    // Whoever is not signed in is told nothing, not even whether there is one.
    let mut visitor = hub.browser("en");
    for path in [&*address, "/room/none", &events] {
        let answer = visitor.get(path).await?;
        assert_eq!(answer.leads_to(), Some("/sign-in"), "{path}");
    }
    let mut browser = hub.signed_in("en").await?;
    let page = browser.get(&address).await?;
    assert_eq!(page.status, 200);
    has_headers(&page, PAGE_HEADERS);
    for part in ["<h1 dir=\"auto\">Kitchen</h1>", "Worktop", "Kettle"] {
        assert!(page.body.contains(part), "no {part:?}");
    }
    assert!(!page.body.contains("Hall lamp"));
    let answer = browser.get("/room/none").await?;
    is_about(&answer, Problem::NoRoom, words::GONE_ROOM);

    let mut stream = Client::connect(hub.address).await?;
    let request = browser.head(&format!("GET {events}")) + "\r\n";
    stream.send(request).await?;
    assert_eq!(stream.head().await?.status, 200);
    assert_eq!(stream.part().await?.as_deref(), Some(STILL_THERE));
    hub.report(&hall, "on", json!({}))?;
    hub.report(&plug, "on", json!({}))?;
    // Not the hall.
    let (id, tile) = next_change(&mut stream).await?;
    assert_eq!(id, plug);
    let page = browser.get(&address).await?;
    let on_the_page = tile.replace("\"/action\"", &format!("\"{address}#devices-{plug}\""));
    assert!(page.body.contains(&on_the_page), "{on_the_page}");
    hub.stop().await
}

/// The button of a tile on this page leads back to it.
#[tokio::test]
async fn a_button_in_a_room_leads_back_to_the_room() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (plug, mut device) = hub.add_switched("switch", "Plug", "off", Does::AsAsked)?;
    let kitchen = furnish(&hub, "Kitchen", &[&plug])?;
    let mut browser = hub.signed_in("en").await?;
    let address = format!("/room/{kitchen}");
    let token = browser.get("/").await?.token()?;
    let fields = [
        ("entity", &*plug),
        ("action", "turn_on"),
        ("token", &*token),
    ];
    let answer = browser.post(&address, &fields).await?;
    assert_eq!(answer.leads_to(), Some(&*address), "{answer:?}");
    assert_eq!(asked(&mut device), [Command::ON]);
    hub.stop().await
}

#[tokio::test]
async fn all_lights_go_off_in_a_room_or_in_the_home() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (one, mut first) = hub.add_switched("light", "One", "on", Does::AsAsked)?;
    let (two, mut second) = hub.add_switched("light", "Two", "on", Does::AsAsked)?;
    let (_, mut elsewhere) = hub.add_switched("light", "Three", "on", Does::AsAsked)?;
    // It is no light, whatever is plugged in there.
    let (plug, mut other) = hub.add_switched("switch", "Plug", "on", Does::AsAsked)?;
    let room = furnish(&hub, "Kitchen", &[&one, &two, &plug])?;
    let mut browser = hub.signed_in("en").await?;
    let address = format!("/room/{room}");

    let answer = press(&mut browser, &address, "lights_off").await?;
    assert_eq!(answer.leads_to(), Some(&*address), "{answer:?}");
    assert_eq!(asked(&mut first), [Command::OFF]);
    assert_eq!(asked(&mut second), [Command::OFF]);
    assert_eq!(asked(&mut elsewhere), []);

    let answer = press(&mut browser, "/action", "lights_off").await?;
    assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    // Who is off already is told again: it may have said something wrong.
    for device in [&mut first, &mut second, &mut elsewhere] {
        assert_eq!(asked(device), [Command::OFF]);
    }
    assert_eq!(asked(&mut other), []);

    let answer = press(&mut browser, "/room/none", "lights_off").await?;
    is_about(&answer, Problem::NoRoom, words::GONE_ROOM);
    assert_eq!(asked(&mut elsewhere), []);
    hub.stop().await
}

/// Whoever says "all blinds" does not mean the garage, also when it has not said
/// that it is one, or how it is since the home was started. What the other
/// answer closes has a name in the question.
#[tokio::test]
async fn a_door_closes_only_when_somebody_has_said_so() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut covers = Vec::new();
    for (name, state, class) in [
        ("Shutter", "open", Some("shutter")),
        ("Garage", "open", Some("garage")),
        ("Gate", "unknown", Some("gate")),
        ("Relay", "open", None),
        ("Skylight", "open", Some("window")),
        ("Trapdoor", "unknown", None),
    ] {
        let (id, device) = hub.add_switched("cover", name, state, Does::AsAsked)?;
        let says = class.map_or_else(|| json!({}), |class| json!({ "device_class": class }));
        hub.report(&id, state, says.clone())?;
        covers.push((id, state, says, device));
    }
    let ids: Vec<&str> = covers.iter().map(|(id, ..)| &**id).collect();
    let room = furnish(&hub, "Hall", &ids)?;
    let mut browser = hub.signed_in("en").await?;
    let names = ["Garage", "Gate", "Relay", "Skylight", "Trapdoor"];
    let names = names.map(|name| format!("<bdi>{name}</bdi>")).join(", ");
    let question = format!("<p>Close these too? {names}</p>");
    for page in ["/", &*format!("/room/{room}")] {
        let page = browser.get(page).await?;
        assert!(page.body.contains(&question), "{page:?}");
    }
    let close = Command::Cover(Cover::Close);
    for address in ["/action", &*format!("/room/{room}")] {
        for (word, how_many) in [("blinds_down", 1), ("everything_closed", 6)] {
            for (id, state, says, _) in &covers {
                hub.report(id, state, says.clone())?;
            }
            let answer = press(&mut browser, address, word).await?;
            assert_eq!(answer.status, 303, "{answer:?}");
            for (number, (id, .., device)) in covers.iter_mut().enumerate() {
                let expected: &[Command] = if number < how_many {
                    std::slice::from_ref(&close)
                } else {
                    &[]
                };
                assert_eq!(asked(device), expected, "{word}: {id}");
            }
        }
    }
    hub.stop().await
}

/// In a home whose covers do not say what they are there is no "only the blinds",
/// and a page from before that has it is told that nothing was done.
#[tokio::test]
async fn covers_that_say_nothing_are_closed_with_one_answer() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (_, mut one) = hub.add_switched("cover", "One", "open", Does::AsAsked)?;
    let (_, mut two) = hub.add_switched("cover", "Two", "open", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let page = browser.get("/").await?;
    let question = "<p>Close these? <bdi>One</bdi>, <bdi>Two</bdi></p>";
    assert!(page.body.contains(question), "{page:?}");
    assert!(!page.body.contains("value=\"blinds_down\""), "{page:?}");
    let answer = press(&mut browser, "/action", "blinds_down").await?;
    is_about(&answer, Problem::OldPage, words::OLD_PAGE);
    assert_eq!((asked(&mut one), asked(&mut two)), (vec![], vec![]));
    let answer = press(&mut browser, "/action", "everything_closed").await?;
    assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    let close = [Command::Cover(Cover::Close)];
    assert_eq!(asked(&mut one), close);
    assert_eq!(asked(&mut two), close);
    hub.stop().await
}

#[tokio::test]
async fn one_that_does_not_answer_keeps_nobody_from_going_off() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (_, mut first) = hub.add_switched("light", "One", "on", Does::AsAsked)?;
    hub.add_switched("light", "Two", "on", Does::Nothing(&OUT_OF_REACH))?;
    let (_, mut last) = hub.add_switched("light", "Three", "on", Does::AsAsked)?;
    let mut browser = hub.signed_in("en").await?;
    let answer = press(&mut browser, "/action", "lights_off").await?;
    is_about(&answer, Problem::NotAll, words::NOT_ALL);
    assert_eq!(asked(&mut first), [Command::OFF]);
    assert_eq!(asked(&mut last), [Command::OFF]);
    hub.stop().await
}

#[tokio::test]
async fn nobody_else_turns_the_lights_off() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (_, mut lamp) = hub.add_switched("light", "Lamp", "on", Does::AsAsked)?;
    let mut visitor = hub.browser("en");
    let fields = [("action", "lights_off")];
    let answer = visitor.post("/action", &fields).await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"));
    let mut browser = hub.signed_in("en").await?;
    let answer = browser.post("/action", &fields).await?;
    is_about(&answer, Problem::OldPage, words::OLD_PAGE);
    let token = browser.get("/").await?.token()?;
    let fields = [("action", "lights_off"), ("token", &*token)];
    let request = browser.form("/action", "http://192.0.2.1", &fields);
    let answer = browser.ask(&request).await?;
    is_about(&answer, Problem::OldPage, words::OLD_PAGE);
    assert_eq!(lamp.try_recv(), Err(TryRecvError::Empty));
    hub.stop().await
}

/// A room that somebody removes is gone from its page as well.
#[tokio::test]
async fn the_page_of_a_room_hears_when_another_device_comes() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let room = furnish(&hub, "Kitchen", &[])?;
    let mut browser = hub.signed_in("en").await?;
    let page = browser.get(&format!("/room/{room}")).await?;
    assert!(
        page.body
            .contains(words::EMPTY_ROOM.text(cave_home_portal::label::Lang::En))
    );
    let mut stream = Client::connect(hub.address).await?;
    let request = browser.head(&format!("GET /events?page=/room/{room}")) + "\r\n";
    stream.send(request).await?;
    stream.head().await?;
    assert_eq!(stream.part().await?.as_deref(), Some(STILL_THERE));
    // Somebody brings the lamp there on the page of the lamp.
    let token = browser.get("/").await?.token()?;
    let fields = [
        ("entity", &*lamp),
        ("action", "rename"),
        ("name", "Lamp"),
        ("room", &*room),
        ("new-room", ""),
        ("token", &*token),
    ];
    let answer = browser.post(&format!("/device/{lamp}"), &fields).await?;
    assert_eq!(answer.status, 303, "{answer:?}");
    assert_eq!(stream.part().await?.as_deref(), Some(HOME_CHANGED));
    let page = browser.get(&format!("/room/{room}")).await?;
    assert!(page.body.contains(&format!("data-entity=\"{lamp}\"")));
    hub.stop().await
}
