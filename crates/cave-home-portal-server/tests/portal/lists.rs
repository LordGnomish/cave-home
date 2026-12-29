// SPDX-License-Identifier: Apache-2.0
//! The page of a list, with real lists.

use crate::client::{Answer, Browser, for_a_page};
use crate::serving::has_headers;
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_automation::event_bus::{EVENT_CALL_SERVICE, Event};
use cave_home_household::home::{ListConfig, Lists, ListsConfig};
use cave_home_hub::TestClock;
use cave_home_portal::label::Lang;
use cave_home_portal::page::Problem;
use cave_home_portal::serving::{LONGEST_ENTRY, PAGE_HEADERS};
use cave_home_portal::words;
use serde_json::{Value, json};
use std::fs;
use std::sync::Arc;
use std::sync::mpsc::channel;
use time::macros::datetime;

const SHOPPING: &str = "/list/shopping";

/// A home with `todo.shopping`, on 24 December 2026 at nine in Berlin.
async fn start(folder: &Scratch) -> Result<(Hub, Lists), TestError> {
    let hands = TestClock::at(datetime!(2026-12-24 08:00 UTC));
    let clock = hands.clock().in_zone("Europe/Berlin")?;
    let hub = Hub::start_by(clock, folder.path()).await?;
    let lists = vec![ListConfig {
        id: "shopping".to_owned(),
        name: "Shopping".to_owned(),
    }];
    let lists = Lists::start(ListsConfig { lists }, hub.home.clone()).await?;
    Ok((hub, lists))
}

async fn items(hub: &Hub) -> Result<Vec<Value>, TestError> {
    let data = json!({ "entity_id": "todo.shopping" });
    let services = hub.home.services();
    let answer = services.call("todo", "get_items", Some(data), None, true);
    let answer = answer.await?.ok_or("no answer")?;
    let items = answer["todo.shopping"]["items"].as_array().cloned();
    Ok(items.ok_or("no items")?)
}

/// The name of each entry, and whether it is done.
async fn names(hub: &Hub) -> Result<Vec<(String, bool)>, TestError> {
    let items = items(hub).await?;
    let name = |item: &Value| item["summary"].as_str().unwrap_or_default().to_owned();
    let items = items.iter();
    Ok(items
        .map(|item| (name(item), item["status"] == "completed"))
        .collect())
}

/// Send a form of the page.
async fn send(browser: &mut Browser, fields: &[(&str, &str)]) -> Result<Answer, TestError> {
    let token = browser.get(SHOPPING).await?.token()?;
    let mut fields = fields.to_vec();
    fields.push(("token", &token));
    browser.post(SHOPPING, &fields).await
}

async fn id_of(hub: &Hub, name: &str) -> Result<String, TestError> {
    let items = items(hub).await?;
    let item = items.iter().find(|item| item["summary"] == name);
    let id = item.and_then(|item| item["uid"].as_str());
    Ok(id.ok_or("no such entry")?.to_owned())
}

#[tokio::test]
async fn a_family_shares_a_list() -> TestResult {
    let folder = Scratch::new()?;
    let (hub, lists) = start(&folder).await?;
    let mut ada = hub.signed_in("en").await?;
    let mut ben = hub.signed_in("en").await?;
    let home = ada.get("/").await?.body;
    assert!(home.contains("href=\"/list/shopping\""), "{home}");
    let page = ada.get(SHOPPING).await?;
    assert_eq!(page.status, 200);
    has_headers(&page, PAGE_HEADERS);
    assert!(
        page.body
            .contains(words::NOTHING_ON_THE_LIST.text(Lang::En))
    );

    for name in [" Milk ", "Bread & butter"] {
        let answer = send(&mut ada, &[("action", "add"), ("name", name)]).await?;
        assert_eq!(answer.leads_to(), Some(SHOPPING), "{answer:?}");
    }
    let page = ben.get(SHOPPING).await?.body;
    assert!(
        page.contains("Milk") && page.contains("Bread &amp; butter"),
        "{page}"
    );

    let milk = id_of(&hub, "Milk").await?;
    let expected = |milk: bool| {
        vec![
            ("Milk".to_owned(), milk),
            ("Bread & butter".to_owned(), false),
        ]
    };
    for (action, is_done) in [("tick-off", true), ("tick-off", true), ("put-back", false)] {
        send(&mut ben, &[("action", action), ("entry", &milk)]).await?;
        assert_eq!(names(&hub).await?, expected(is_done));
    }
    send(&mut ben, &[("action", "tick-off"), ("entry", &milk)]).await?;
    send(&mut ada, &[("action", "remove-done")]).await?;
    assert_eq!(names(&hub).await?.len(), 1);
    let bread = id_of(&hub, "Bread & butter").await?;
    // The second one has pressed it on a page from before, and is not told off.
    for browser in [&mut ada, &mut ben] {
        let answer = send(browser, &[("action", "remove"), ("entry", &bread)]).await?;
        assert_eq!(answer.leads_to(), Some(SHOPPING), "{answer:?}");
        assert!(!browser.get(SHOPPING).await?.body.contains("role=\"alert\""));
    }
    assert_eq!(names(&hub).await?.len(), 0);
    lists.stop().await;
    hub.stop().await
}

/// Two people think of the same, or one of them presses twice.
#[tokio::test]
async fn what_is_on_the_list_is_not_added_again() -> TestResult {
    let folder = Scratch::new()?;
    let (hub, lists) = start(&folder).await?;
    let mut browser = hub.signed_in("en").await?;
    for name in ["Milk", "milk", " MILK", "", "   "] {
        let answer = send(&mut browser, &[("action", "add"), ("name", name)]).await?;
        assert_eq!(answer.leads_to(), Some(SHOPPING), "{name:?}: {answer:?}");
        let page = browser.get(SHOPPING).await?.body;
        assert!(!page.contains("role=\"alert\""), "{name:?}: {page}");
    }
    assert_eq!(names(&hub).await?, [("Milk".to_owned(), false)]);
    // What was bought last week is needed once more.
    let milk = id_of(&hub, "Milk").await?;
    send(&mut browser, &[("action", "tick-off"), ("entry", &milk)]).await?;
    send(&mut browser, &[("action", "add"), ("name", "Milk")]).await?;
    let expected = [("Milk".to_owned(), true), ("Milk".to_owned(), false)];
    assert_eq!(names(&hub).await?, expected);
    lists.stop().await;
    hub.stop().await
}

/// They do so at the same moment.
#[tokio::test]
async fn what_two_people_add_at_once_is_there_once() -> TestResult {
    let folder = Scratch::new()?;
    let (hub, lists) = start(&folder).await?;
    let (mut ada, mut ben) = (hub.signed_in("en").await?, hub.signed_in("en").await?);
    for number in 1..=30 {
        let name = format!("Thing {number}");
        let fields = [("action", "add"), ("name", &*name)];
        tokio::try_join!(send(&mut ada, &fields), send(&mut ben, &fields))?;
        assert_eq!(names(&hub).await?.len(), number, "{name}");
    }
    lists.stop().await;
    hub.stop().await
}

/// The disk is full, say. Whoever looks after the hub finds that in the log.
#[tokio::test]
async fn the_log_says_why_nothing_was_written() -> TestResult {
    let folder = Scratch::new()?;
    let (hub, lists) = start(&folder).await?;
    let mut browser = hub.signed_in("en").await?;
    // A file stands where the folder of the lists belongs.
    fs::write(folder.path().join("lists"), "")?;
    let answer = send(&mut browser, &[("action", "add"), ("name", "Milk")]).await?;
    assert_eq!(answer.status, Problem::Hub.status(), "{answer:?}");
    let lines = hub.lines.all();
    let line = lines.last().ok_or("no line")?;
    assert!(line.contains("the disk of your home"), "{line}");
    lists.stop().await;
    hub.stop().await
}

#[tokio::test]
async fn an_entry_says_until_when() -> TestResult {
    let folder = Scratch::new()?;
    let (hub, lists) = start(&folder).await?;
    for (name, field, due) in [
        ("a", "due_date", "2026-12-24"),
        ("b", "due_date", "2026-12-23"),
        ("c", "due_datetime", "2026-12-25 15:30:00"),
    ] {
        let mut data = json!({ "entity_id": "todo.shopping", "item": name, "description": "Two" });
        data[field] = json!(due);
        let services = hub.home.services();
        services
            .call("todo", "add_item", Some(data), None, false)
            .await?;
    }
    let page = hub.signed_in("en").await?.get(SHOPPING).await?.body;
    for says in ["by today<", "by yesterday<", "by tomorrow, 15:30<", ">Two<"] {
        assert!(page.contains(says), "{says}: {page}");
    }
    lists.stop().await;
    hub.stop().await
}

/// What a browser would not send changes nothing, and the page says so.
#[tokio::test]
async fn a_form_that_is_not_of_the_page_changes_nothing() -> TestResult {
    let folder = Scratch::new()?;
    let (hub, lists) = start(&folder).await?;
    let mut browser = hub.signed_in("en").await?;
    send(&mut browser, &[("action", "add"), ("name", "Milk")]).await?;
    let before = items(&hub).await?;
    let long = "x".repeat(LONGEST_ENTRY + 1);
    let milk = id_of(&hub, "Milk").await?;
    let token = browser.get(SHOPPING).await?.token()?;
    for fields in [
        vec![("action", "add"), ("name", "Tea"), ("token", "another")],
        vec![("action", "add"), ("name", "Tea")],
        vec![("action", "add"), ("name", &long), ("token", &token)],
        vec![("action", "add"), ("token", &token)],
        vec![("action", "remove"), ("token", &token)],
        vec![("action", "empty"), ("entry", &milk), ("token", &token)],
    ] {
        let origin = format!("http://{}", hub.address);
        let request = browser.form(SHOPPING, &origin, &fields);
        let answer = browser.ask(&for_a_page(&request)).await?;
        assert_eq!(answer.leads_to(), Some(SHOPPING), "{fields:?}: {answer:?}");
        assert_eq!(items(&hub).await?, before, "{fields:?}");
        let page = browser.get(SHOPPING).await?.body;
        assert!(page.contains("role=\"alert\""), "{fields:?}");
    }
    // Nobody who is not signed in sees it, or writes on it.
    let mut stranger = hub.browser("en");
    assert_eq!(stranger.get(SHOPPING).await?.leads_to(), Some("/sign-in"));
    let fields = [("action", "add"), ("name", "Tea"), ("token", &*token)];
    let answer = stranger.post(SHOPPING, &fields).await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"));
    // A page from elsewhere has a button of its own.
    let request = browser.form(SHOPPING, "http://example.org", &fields);
    browser.ask(&for_a_page(&request)).await?;
    assert_eq!(items(&hub).await?, before);
    lists.stop().await;
    hub.stop().await
}

#[tokio::test]
async fn a_list_that_cannot_be_read_or_is_not_there() -> TestResult {
    let folder = Scratch::new()?;
    fs::create_dir_all(folder.path().join("lists"))?;
    fs::write(folder.path().join("lists/shopping.json"), "{")?;
    let (hub, lists) = start(&folder).await?;
    let mut browser = hub.signed_in("en").await?;
    let (sender, asked) = channel();
    let note = move |event: &Event| drop(sender.send(event.data["service"].clone()));
    let bus = hub.home.bus();
    let _listening = bus.async_listen_dyn(EVENT_CALL_SERVICE, Arc::new(note));
    let page = browser.get(SHOPPING).await?;
    // The log would have a line for it at every visit.
    assert_eq!(asked.try_iter().count(), 0);
    assert_eq!(page.status, 200);
    assert!(page.body.contains(words::SILENT_LIST.text(Lang::En)));
    for path in ["/list/jobs", "/list/", "/list/a.b"] {
        assert_eq!(browser.get(path).await?.status, 404, "{path}");
    }
    lists.stop().await;
    hub.stop().await
}
