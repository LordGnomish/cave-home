// SPDX-License-Identifier: Apache-2.0
//! What people come in by opens when somebody has answered the question, and not
//! by a form without that answer: one of a page of before, or a second press.

use crate::client::{Answer, Browser};
use crate::support::{Does, Hub, Scratch, TestError, TestResult};
use cave_home_hub::Command;
use cave_home_hub::command::{Cover, Lock};
use serde_json::{Value, json};
use tokio::sync::mpsc::error::TryRecvError;

/// Send the form for `word` to `path`, with this answer to the question or with
/// none.
async fn press(
    browser: &mut Browser,
    path: &str,
    [id, word]: [&str; 2],
    sure: Option<&str>,
) -> Result<Answer, TestError> {
    let token = browser.get("/sign-out").await?.token()?;
    let mut fields = vec![("entity", id), ("action", word), ("token", &*token)];
    fields.extend(sure.map(|sure| ("sure", sure)));
    browser.post(path, &fields).await
}

/// To close, to lock and to stop is always one press.
#[tokio::test]
async fn a_door_opens_when_somebody_has_said_yes() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let hall = hub.home.areas().create("Hall")?.id;
    let mut browser = hub.signed_in("en").await?;
    let class = |class: &str| json!({ "device_class": class });
    let cover = |state, word, what| (state, word, Command::Cover(what));
    let lock = |state, word, what| (state, word, Command::Lock(what, None));
    let of_a_cover = [
        cover("closed", "open", Cover::Open),
        cover("open", "close", Cover::Close),
    ];
    let of_a_lock = [
        lock("locked", "unlock", Lock::Unlock),
        lock("unlocked", "lock", Lock::Lock),
    ];
    for (domain, says, [opens, closes]) in [
        ("cover", class("garage"), &of_a_cover),
        ("cover", class("gate"), &of_a_cover),
        ("cover", class("door"), &of_a_cover),
        // It has not said what it is.
        ("cover", json!({}), &of_a_cover),
        ("lock", json!({}), &of_a_lock),
    ] {
        let name = format!("Door {says}");
        let (id, mut asked) = hub.add_switched(domain, &name, opens.0, Does::AsAsked)?;
        hub.home.entities().set_area(&id, Some(&hall))?;
        let page = format!("/device/{id}");
        for path in ["/action", &format!("/room/{hall}"), &page] {
            let (state, word, command) = opens;
            hub.report(&id, state, says.clone())?;
            for sure in [None, Some(""), Some("no")] {
                let answer = press(&mut browser, path, [&id, word], sure).await?;
                assert_eq!(answer.status, 409, "{path} {id} {sure:?}: {answer:?}");
                assert!(answer.body.contains("Nothing has opened yet"), "{answer:?}");
                assert_eq!(asked.try_recv(), Err(TryRecvError::Empty), "{path} {id}");
            }
            let answer = press(&mut browser, path, [&id, word], Some("yes")).await?;
            assert_eq!(answer.status, 303, "{path} {id}: {answer:?}");
            assert_eq!(asked.try_recv().as_ref(), Ok(command), "{path} {id}");

            let (state, word, command) = closes;
            hub.report(&id, state, says.clone())?;
            let answer = press(&mut browser, path, [&id, word], None).await?;
            assert_eq!(answer.status, 303, "{path} {id}: {answer:?}");
            assert_eq!(asked.try_recv().as_ref(), Ok(command), "{path} {id}");
        }
        if domain == "cover" {
            hub.report(&id, "opening", says)?;
            let answer = press(&mut browser, &page, [&id, "stop"], None).await?;
            assert_eq!(answer.status, 303, "{id}: {answer:?}");
            assert_eq!(asked.try_recv(), Ok(Command::Cover(Cover::Stop)), "{id}");
        }
    }
    hub.stop().await
}

/// A browser without the script comes to the question. No other word of a form
/// is a way around it.
#[tokio::test]
async fn whoever_has_not_been_asked_is_asked() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (id, mut asked) = hub.add_switched("cover", "Garage door", "closed", Does::AsAsked)?;
    let hall = hub.home.areas().create("Hall")?.id;
    hub.home.entities().set_area(&id, Some(&hall))?;
    let says: Value = json!({ "device_class": "garage", "current_position": 0 });
    hub.report(&id, "closed", says)?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    let page = format!("/device/{id}");
    for path in ["/action", &format!("/room/{hall}"), &page] {
        let fields = [("entity", &*id), ("action", "open"), ("token", &*token)];
        let answer = browser.submit(path, &fields).await?;
        assert_eq!(answer.leads_to(), Some(&*format!("{page}#ask")), "{path}");
        let shown = browser.get(&page).await?.body;
        assert!(shown.contains("Nothing has opened yet. Answer the question first."));
        let question = shown.split_once("id=\"ask\"").ok_or("no question")?.1;
        assert!(question.starts_with(" open"), "{question}");
        let sentence = "<p>Open <bdi>Garage door</bdi> (<bdi>Hall</bdi>)?</p>";
        assert!(question.contains(sentence), "{question}");
        // Whoever comes later finds it closed.
        let again = browser.get(&page).await?.body;
        assert!(again.contains("id=\"ask\">"), "{again}");
    }
    for (word, value) in [("position", "50"), ("toggle", ""), ("run", "")] {
        let fields = [
            ("entity", &*id),
            ("action", word),
            ("value", value),
            ("sure", "yes"),
            ("token", &*token),
        ];
        for path in ["/action", &page] {
            let answer = browser.post(path, &fields).await?;
            assert_eq!(answer.status, 403, "{path} {word}: {answer:?}");
        }
    }
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    hub.stop().await
}

/// A scene says what it opens, and the page asks if people come in by that. One
/// that locks the doors, or opens the blinds, is one press.
#[tokio::test]
async fn a_scene_that_opens_a_door_asks_first() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let add = |domain: &str, name: &str| -> Result<String, TestError> {
        Ok(hub.add_switched(domain, name, "closed", Does::AsAsked)?.0)
    };
    let (garage, relay) = (add("cover", "Garage")?, add("cover", "Relay")?);
    let (blind, door) = (add("cover", "Blind")?, add("lock", "Front door")?);
    for (id, class) in [(&garage, "garage"), (&blind, "blind")] {
        hub.report(id, "closed", json!({ "device_class": class }))?;
    }
    let (scene, mut asked) = hub.add_switched("scene", "Evening", "unknown", Does::AsAsked)?;
    let all = [&garage, &relay, &blind, &door];
    let page = format!("/device/{scene}");
    let mut browser = hub.signed_in("en").await?;
    for (opens, names) in [
        (json!([garage]), Some("<bdi>Garage</bdi>. Run it?")),
        (json!([relay, blind]), Some("<bdi>Relay</bdi>. Run it?")),
        (
            json!([blind, door, garage]),
            Some("<bdi>Front door</bdi>, <bdi>Garage</bdi>. Run it?"),
        ),
        (json!([blind]), None),
        // It is gone, and a scene does nothing with it.
        (json!(["cover.gone"]), None),
        (json!([]), None),
        (Value::Null, None),
    ] {
        let says = json!({ "entity_id": all, "opens": opens });
        hub.report(&scene, "unknown", says)?;
        let shown = browser.get("/").await?.body;
        assert_eq!(
            shown.contains("This also opens "),
            names.is_some(),
            "{opens}"
        );
        if let Some(names) = names {
            assert!(shown.contains(names), "{opens}: {shown}");
            for path in ["/action", &page] {
                let answer = press(&mut browser, path, [&scene, "run"], None).await?;
                assert_eq!(answer.status, 409, "{path} {opens}: {answer:?}");
                assert_eq!(asked.try_recv(), Err(TryRecvError::Empty), "{opens}");
            }
        }
        let sure = names.map(|_| "yes");
        for path in ["/action", &page] {
            let answer = press(&mut browser, path, [&scene, "run"], sure).await?;
            assert_eq!(answer.status, 303, "{path} {opens}: {answer:?}");
            assert_eq!(asked.try_recv(), Ok(Command::Activate(None)), "{opens}");
        }
    }
    hub.stop().await
}
