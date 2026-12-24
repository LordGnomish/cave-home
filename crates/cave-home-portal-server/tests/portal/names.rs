// SPDX-License-Identifier: Apache-2.0
//! Giving a device another name and another room, and a room another name.

use crate::client::{Answer, Browser};
use crate::device_page::{is_about, part_of};
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_portal::page::Problem;
use cave_home_portal::words;
use serde_json::json;

/// Send the form for a name from the page at `address`, with `fields` besides
/// the usual ones.
async fn save(
    browser: &mut Browser,
    address: &str,
    fields: &[(&str, &str)],
) -> Result<Answer, TestError> {
    // The one page that has a form whatever is in the home.
    let token = browser.get("/sign-out").await?.token()?;
    let mut all = vec![("action", "rename"), ("token", &*token)];
    all.extend_from_slice(fields);
    browser.post(address, &all).await
}

/// The name the home has for `id`, and the id of the room it is in.
fn name_and_room(hub: &Hub, id: &str) -> Result<(String, Option<String>), TestError> {
    let state = hub.home.states().get(id).ok_or("it is gone")?;
    let room = hub.home.entities().area_of(id);
    Ok((state.name(), room.map(|room| room.id)))
}

fn there(name: &str, room: &str) -> (String, Option<String>) {
    (name.to_owned(), Some(room.to_owned()))
}

#[tokio::test]
async fn a_device_gets_another_name_and_room_and_keeps_its_id() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    let kitchen = hub.home.areas().create("Kitchen")?.id;
    let mut browser = hub.signed_in("en").await?;
    let page = format!("/device/{lamp}");
    let fields = [
        ("name", " Reading lamp "),
        ("room", &*kitchen),
        ("new-room", ""),
    ];
    let answer = save(&mut browser, &page, &fields).await?;
    assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
    assert_eq!(name_and_room(&hub, &lamp)?, there("Reading lamp", &kitchen));
    // The page is the same one, because rules and scenes go by the id.
    let after = browser.get(&page).await?;
    assert_eq!(after.status, 200);
    for part in [
        "Reading lamp</h1>",
        "href=\"/room/kitchen\"",
        ">Kitchen</a>",
    ] {
        assert!(after.body.contains(part), "no {part:?}");
    }

    // Out of the room again, and with the name it has given itself.
    let fields = [("name", "  "), ("room", ""), ("new-room", "")];
    let answer = save(&mut browser, &page, &fields).await?;
    assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
    assert_eq!(name_and_room(&hub, &lamp)?, ("Lamp".to_owned(), None));
    hub.stop().await
}

/// Whoever changes the room alone has not given the device a name: when it
/// calls itself something else one day, the page says so.
#[tokio::test]
async fn a_name_that_is_the_same_is_no_other_name() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    // Longer than somebody can write on the page.
    let own = "Lamp ".repeat(40);
    let own = own.trim();
    let lamp = hub.add("light", own, Some(("on", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    let page = format!("/device/{lamp}");
    for (written, room) in [(own, "Attic"), (&*format!(" {own} "), "Hall")] {
        let fields = [("name", written), ("room", ""), ("new-room", room)];
        let answer = save(&mut browser, &page, &fields).await?;
        assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
        let expected = there(own, &room.to_lowercase());
        assert_eq!(name_and_room(&hub, &lamp)?, expected);
        let entry = hub.home.entities().get(&lamp).ok_or("it is gone")?;
        assert_eq!(entry.name, None, "{written:?}");
    }
    hub.stop().await
}

/// Whoever copies a name from somewhere may copy more than there is to see.
#[tokio::test]
async fn a_name_has_nothing_in_it_that_nobody_sees() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    let page = format!("/device/{lamp}");
    let fields = [
        ("name", "\u{1}Reading \u{7f}lamp\r\n"),
        ("room", ""),
        ("new-room", "Kit\u{8}chen\u{85}"),
    ];
    let answer = save(&mut browser, &page, &fields).await?;
    assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
    assert_eq!(
        name_and_room(&hub, &lamp)?,
        there("Reading lamp", "kitchen")
    );
    let room = hub.home.areas().get("kitchen").ok_or("no room")?;
    assert_eq!(room.name, "Kitchen");
    hub.stop().await
}

#[tokio::test]
async fn a_new_room_is_made_for_a_device() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    let kitchen = hub.home.areas().create("Kitchen")?.id;
    let mut browser = hub.signed_in("en").await?;
    let page = format!("/device/{lamp}");
    for (new, room, rooms) in [
        ("Dachboden", "dachboden", 2),
        // The room that is there already, however somebody writes it.
        ("kitchen", &*kitchen, 2),
        ("dach boden", "dachboden", 2),
        ("KITCHEN", &*kitchen, 2),
        ("Küche", "kuche", 3),
    ] {
        // What is written there goes before what is chosen above it.
        let fields = [("name", "Lamp"), ("room", ""), ("new-room", new)];
        let answer = save(&mut browser, &page, &fields).await?;
        assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
        assert_eq!(name_and_room(&hub, &lamp)?, there("Lamp", room), "{new}");
        assert_eq!(hub.home.areas().list().len(), rooms, "{new}");
    }
    let names: Vec<_> = hub
        .home
        .areas()
        .list()
        .into_iter()
        .map(|room| room.name)
        .collect();
    assert_eq!(names, ["Dachboden", "Kitchen", "Küche"]);
    hub.stop().await
}

/// A motion sensor measures the temperature as well: both are where it is. Two
/// lamps of one switch can be in two rooms.
#[tokio::test]
async fn what_belongs_to_a_device_comes_along_if_somebody_wants_it() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let motion = hub
        .home
        .add_entity(part_of("one", "binary_sensor", "Motion"), None)?;
    let warm = hub
        .home
        .add_entity(part_of("one", "sensor", "Warm"), None)?;
    for room in ["Hall", "Attic", "Kitchen"] {
        hub.home.areas().create(room)?;
    }
    let mut browser = hub.signed_in("en").await?;
    let page = format!("/device/{motion}");
    let both = |hub: &Hub| -> Result<_, TestError> {
        Ok((name_and_room(hub, &motion)?.1, name_and_room(hub, &warm)?.1))
    };
    let at = |room: &str| Some(room.to_owned());
    for (room, along, expected) in [
        ("hall", true, (at("hall"), at("hall"))),
        ("attic", false, (at("attic"), at("hall"))),
        // It has a room of its own now, and follows again if it is asked to.
        ("kitchen", true, (at("kitchen"), at("kitchen"))),
        ("", true, (None, None)),
    ] {
        let mut fields = vec![("name", "Motion"), ("room", room), ("new-room", "")];
        if along {
            fields.push(("others", "yes"));
        }
        let answer = save(&mut browser, &page, &fields).await?;
        assert_eq!(answer.status, 303, "{answer:?}");
        assert_eq!(both(&hub)?, expected, "{room}");
    }
    // Another name alone moves nothing.
    hub.home.entities().set_area(&motion, Some("attic"))?;
    hub.home.entities().set_area(&warm, Some("hall"))?;
    let fields = [
        ("name", "Stairs"),
        ("room", "attic"),
        ("new-room", ""),
        ("others", "yes"),
    ];
    let answer = save(&mut browser, &page, &fields).await?;
    assert_eq!(answer.status, 303, "{answer:?}");
    assert_eq!(both(&hub)?, (at("attic"), at("hall")));
    hub.stop().await
}

/// Many a lamp has a part besides it that no page shows, for a new version of its
/// program. The page does not ask about that one. It goes where the lamp goes,
/// and does not keep it anywhere.
#[tokio::test]
async fn a_part_that_no_page_shows_comes_along() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let add = |domain, name| hub.home.add_entity(part_of("one", domain, name), None);
    let (lamp, update) = (add("light", "Lamp")?, add("update", "Program")?);
    for room in ["Hall", "Attic"] {
        hub.home.areas().create(room)?;
    }
    let device = hub.home.entities().get(&lamp);
    let device = device.and_then(|lamp| lamp.device_id).ok_or("no device")?;
    hub.home.devices().set_area(&device, Some("hall"))?;
    let mut browser = hub.signed_in("en").await?;
    let page = format!("/device/{lamp}");
    assert!(!browser.get(&page).await?.body.contains("name=\"others\""));
    for room in ["", "attic", "", "hall"] {
        let fields = [("name", "Lamp"), ("room", room), ("new-room", "")];
        let answer = save(&mut browser, &page, &fields).await?;
        assert_eq!(answer.status, 303, "{answer:?}");
        for id in [&lamp, &update] {
            let is_in = hub.home.entities().area_of(id).map(|room| room.id);
            assert_eq!(is_in.unwrap_or_default(), room, "{id}");
        }
    }
    hub.stop().await
}

#[tokio::test]
async fn a_name_that_cannot_be_used_changes_nothing() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    let kitchen = hub.home.areas().create("Kitchen")?.id;
    hub.home.entities().set_area(&lamp, Some(&kitchen))?;
    let mut browser = hub.signed_in("en").await?;
    let page = format!("/device/{lamp}");
    let long = "x".repeat(101);
    let room = Problem::RoomWithoutName;
    let old = (Problem::OldPage, words::OLD_PAGE);
    let cases: [(&[(&str, &str)], _); 7] = [
        (
            &[("name", "A"), ("room", ""), ("new-room", "?!")],
            (room, words::ROOM_NEEDS_A_NAME),
        ),
        (
            &[("name", "A"), ("room", "attic"), ("new-room", "")],
            (Problem::NoRoom, words::GONE_ROOM),
        ),
        (&[("name", &*long), ("room", ""), ("new-room", "")], old),
        (&[("name", "A"), ("room", ""), ("new-room", &*long)], old),
        // Fields that the page has are missing.
        (&[("room", ""), ("new-room", "")], old),
        (&[("name", "A"), ("new-room", "")], old),
        (&[("name", "A"), ("room", "")], old),
    ];
    for (fields, (problem, says)) in cases {
        let answer = save(&mut browser, &page, fields).await?;
        is_about(&answer, problem, says);
        assert_eq!(
            name_and_room(&hub, &lamp)?,
            there("Lamp", &kitchen),
            "{fields:?}"
        );
        assert_eq!(hub.home.areas().list().len(), 1, "{fields:?}");
    }
    let fields = [("name", "A"), ("room", ""), ("new-room", "")];
    let answer = save(&mut browser, "/device/light.none", &fields).await?;
    is_about(&answer, Problem::NoDevice, words::NO_DEVICE);
    hub.stop().await
}

#[tokio::test]
async fn a_room_gets_another_name_and_keeps_its_id() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let kitchen = hub.home.areas().create("Kitchen")?.id;
    hub.home.areas().create("Hall")?;
    let mut browser = hub.signed_in("en").await?;
    let page = format!("/room/{kitchen}");
    let long = "x".repeat(101);
    for (name, problem) in [
        ("Küche", None),
        ("KÜCHE", None),
        ("KÜCHE", None),
        ("hall", Some((Problem::RoomExists, words::ROOM_EXISTS))),
        (
            "",
            Some((Problem::RoomWithoutName, words::ROOM_NEEDS_A_NAME)),
        ),
        (
            "...",
            Some((Problem::RoomWithoutName, words::ROOM_NEEDS_A_NAME)),
        ),
        (&*long, Some((Problem::OldPage, words::OLD_PAGE))),
    ] {
        let answer = save(&mut browser, &page, &[("name", name)]).await?;
        if let Some((problem, says)) = problem {
            is_about(&answer, problem, says);
        } else {
            assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
            let room = hub.home.areas().get(&kitchen).ok_or("it is gone")?;
            assert_eq!(room.name, name);
        }
    }
    let answer = save(&mut browser, "/room/none", &[("name", "A")]).await?;
    is_about(&answer, Problem::NoRoom, words::GONE_ROOM);
    hub.stop().await
}

/// It is still so after the hub was started again.
#[tokio::test]
async fn names_and_rooms_are_there_after_a_restart() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    let fields = [
        ("name", "Reading lamp"),
        ("room", ""),
        ("new-room", "Attic"),
    ];
    save(&mut browser, &format!("/device/{lamp}"), &fields).await?;
    hub.stop().await?;
    let hub = Hub::start(folder.path()).await?;
    let again = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    assert_eq!(again, lamp);
    assert_eq!(name_and_room(&hub, &lamp)?, there("Reading lamp", "attic"));
    hub.stop().await
}
