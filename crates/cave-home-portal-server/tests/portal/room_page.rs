// SPDX-License-Identifier: Apache-2.0
//! The page of a room, and what is done to everything of one kind at once.

use crate::client::{Answer, Browser, Client};
use crate::device_page::{OUT_OF_REACH, is_about, next_change, part_of};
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

/// Press the button for everything that `word` is about, on the page whose forms
/// go to `address` and which was loaded just now.
async fn press(browser: &mut Browser, address: &str, word: &str) -> Result<Answer, TestError> {
    let page = if address == "/action" { "/" } else { address };
    let named = names_in(&browser.get(page).await?);
    press_with(browser, address, word, &named).await
}

/// The same on a page whose question has these names.
async fn press_with(
    browser: &mut Browser,
    address: &str,
    word: &str,
    named: &[String],
) -> Result<Answer, TestError> {
    let token = browser.get("/sign-out").await?.token()?;
    let mut fields = vec![("action", word), ("token", &*token)];
    if word == "everything_closed" {
        fields.extend(named.iter().map(|id| ("named", &**id)));
    }
    browser.post(address, &fields).await
}

/// The ids of what the question of a page is about.
fn names_in(page: &Answer) -> Vec<String> {
    let fields = page.body.split("name=\"named\" value=\"").skip(1);
    let ids = fields.filter_map(|rest| rest.split_once('"'));
    ids.map(|(id, _)| id.to_owned()).collect()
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

/// Somebody has read the question, and then the gate comes into the home. Whoever
/// says "Yes, close everything" does not mean it.
#[tokio::test]
async fn what_the_question_has_not_named_stays_as_it_is() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let class = |class: &str| json!({ "device_class": class });
    let (blind, mut blind_asked) = hub.add_switched("cover", "Blind", "open", Does::AsAsked)?;
    let (door, mut door_asked) = hub.add_switched("cover", "Door", "open", Does::AsAsked)?;
    hub.report(&blind, "open", class("blind"))?;
    hub.report(&door, "open", class("garage"))?;
    let mut browser = hub.signed_in("en").await?;
    let named = names_in(&browser.get("/").await?);
    assert_eq!(named, [&*door]);
    let (gate, mut gate_asked) = hub.add_switched("cover", "Gate", "open", Does::AsAsked)?;
    hub.report(&gate, "open", class("gate"))?;
    let everything = "everything_closed";
    let answer = press_with(&mut browser, "/action", everything, &named).await?;
    assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    let close = [Command::Cover(Cover::Close)];
    assert_eq!(asked(&mut blind_asked), close);
    assert_eq!(asked(&mut door_asked), close);
    assert_eq!(asked(&mut gate_asked), []);

    // One that has lost its power since: the others close, and the page says
    // that not everything has.
    hub.report(&blind, "open", class("blind"))?;
    hub.home.set_available(&door, false)?;
    let answer = press_with(&mut browser, "/action", everything, &named).await?;
    is_about(&answer, Problem::NotAll, words::NOT_ALL);
    assert_eq!(asked(&mut blind_asked), close);
    // A page from before the question had names in its form says nothing about
    // what somebody has read.
    hub.report(&blind, "open", class("blind"))?;
    let answer = press_with(&mut browser, "/action", everything, &[]).await?;
    is_about(&answer, Problem::OldPage, words::OLD_PAGE);
    assert_eq!(asked(&mut blind_asked), []);
    // No other device closes because its name is in the form.
    let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    for id in [lamp, "cover.none".to_owned()] {
        hub.report(&blind, "open", class("blind"))?;
        let answer = press_with(&mut browser, "/action", everything, &[id]).await?;
        is_about(&answer, Problem::NotAll, words::NOT_ALL);
        assert_eq!(asked(&mut blind_asked), close);
    }
    for device in [&mut blind_asked, &mut door_asked, &mut gate_asked] {
        assert_eq!(asked(device), []);
    }
    hub.stop().await
}

/// The blinds of one room come down, and those of another room stay as they are.
/// So does a door there, whatever the form names.
#[tokio::test]
async fn what_closes_in_a_room_is_in_the_room() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut covers = Vec::new();
    for (name, class) in [("Here", "blind"), ("There", "blind"), ("Garage", "garage")] {
        let (id, device) = hub.add_switched("cover", name, "open", Does::AsAsked)?;
        covers.push((id, json!({ "device_class": class }), device));
    }
    let garage = covers[2].0.clone();
    let room = furnish(&hub, "Kitchen", &[&covers[0].0])?;
    furnish(&hub, "Hall", &[&covers[1].0, &garage])?;
    let mut browser = hub.signed_in("en").await?;
    let address = format!("/room/{room}");
    for (word, named) in [("blinds_down", vec![]), ("everything_closed", vec![garage])] {
        for (id, says, _) in &covers {
            hub.report(id, "open", says.clone())?;
        }
        let answer = press_with(&mut browser, &address, word, &named).await?;
        if named.is_empty() {
            assert_eq!(answer.leads_to(), Some(&*address), "{answer:?}");
        } else {
            is_about(&answer, Problem::NotAll, words::NOT_ALL);
        }
        let asked = covers.iter_mut().map(|(.., device)| asked(device));
        let asked: Vec<Vec<Command>> = asked.collect();
        assert_eq!(
            asked,
            [vec![Command::Cover(Cover::Close)], vec![], vec![]],
            "{word}"
        );
    }
    hub.stop().await
}

/// A blind that only says how it is, and that the home has no way to ask: until
/// now no other blind has moved either.
#[tokio::test]
async fn a_blind_that_cannot_be_asked_keeps_no_other_open() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let blind = || json!({ "device_class": "blind" });
    let mut devices = Vec::new();
    for name in ["One", "Two"] {
        let (id, device) = hub.add_switched("cover", name, "open", Does::AsAsked)?;
        hub.report(&id, "open", blind())?;
        devices.push(device);
    }
    hub.add("cover", "Of the neighbour", Some(("open", blind())))?;
    let (id, _) = hub.add_switched("cover", "Stuck", "open", Does::Nothing(&OUT_OF_REACH))?;
    hub.report(&id, "open", blind())?;
    let mut browser = hub.signed_in("en").await?;
    let before = hub.lines.all().len();
    let answer = press(&mut browser, "/action", "blinds_down").await?;
    is_about(&answer, Problem::NotAll, words::NOT_ALL);
    for device in &mut devices {
        assert_eq!(asked(device), [Command::Cover(Cover::Close)]);
    }
    // The log says why, for all of them in one line.
    let lines = hub.lines.all().split_off(before);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let reasons = "cover.of_the_neighbour: the device cannot do that; \
                   cover.stuck: the device cannot be reached";
    assert!(lines[0].contains(reasons), "{lines:?}");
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

/// Remove the room `id` with the form that its page has when it is empty.
async fn remove(browser: &mut Browser, id: &str) -> Result<Answer, TestError> {
    press(browser, &format!("/room/{id}"), "remove_room").await
}

#[tokio::test]
async fn an_empty_room_can_be_removed() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let room = furnish(&hub, "Attic", &[])?;
    let mut browser = hub.signed_in("en").await?;
    let page = browser.get("/").await?;
    assert!(page.body.contains("href=\"/room/attic\""), "{page:?}");
    let mut stream = Client::connect(hub.address).await?;
    let request = browser.head("GET /events") + "\r\n";
    stream.send(request).await?;
    stream.head().await?;
    assert_eq!(stream.part().await?.as_deref(), Some(STILL_THERE));
    let answer = remove(&mut browser, &room).await?;
    assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    assert_eq!(hub.home.areas().get(&room), None);
    assert_eq!(stream.part().await?.as_deref(), Some(HOME_CHANGED));
    assert!(!browser.get("/").await?.body.contains("Attic"));
    // Somebody else has it open still, and presses the same button.
    let answer = remove(&mut browser, &room).await?;
    is_about(&answer, Problem::NoRoom, words::GONE_ROOM);
    // Only the page of a room has that button.
    for page in ["/action", &format!("/device/{lamp}")] {
        let answer = press_with(&mut browser, page, "remove_room", &[]).await?;
        assert_ne!(answer.status, 303, "{page}: {answer:?}");
    }
    hub.stop().await
}

/// Somebody has brought something there since the page was opened. That may be a
/// thing that no page has a tile for.
#[tokio::test]
async fn a_room_with_something_in_it_stays() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("off", json!({}))))?;
    let robot = hub.add("vacuum", "Robot", Some(("docked", json!({}))))?;
    let button = part_of("one", "light", "Of the hall");
    let hall = hub.home.add_entity(button, None)?;
    let device = hub.home.entities().get(&hall);
    let device = device.and_then(|one| one.device_id).ok_or("no device")?;
    let rooms = ["Kitchen", "Cellar", "Hall"];
    let [kitchen, cellar, hall_room] = [
        furnish(&hub, rooms[0], &[&lamp])?,
        furnish(&hub, rooms[1], &[&robot])?,
        furnish(&hub, rooms[2], &[])?,
    ];
    // The device is in the hall, and its lamp is not.
    hub.home.devices().set_area(&device, Some(&hall_room))?;
    hub.home.entities().set_area(&hall, Some(&kitchen))?;
    let mut browser = hub.signed_in("en").await?;
    for room in [&kitchen, &cellar, &hall_room] {
        let page = browser.get(&format!("/room/{room}")).await?;
        assert!(!page.body.contains("remove_room"), "{room}: {page:?}");
        let answer = remove(&mut browser, room).await?;
        is_about(&answer, Problem::OldPage, words::OLD_PAGE);
        assert!(hub.home.areas().get(room).is_some(), "{room}");
    }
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
