// SPDX-License-Identifier: Apache-2.0
//! What the home says about its copies, on the page of the home and on an open one.

use crate::client::{Browser, Client};
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_hub::NewEntity;
use cave_home_portal::label::{Lang, Phrase};
use cave_home_portal::live::{HOME_CHANGED, STILL_THERE};
use cave_home_portal::words::{self, Words};
use serde_json::json;

/// The two that `cave_home_backup::Nightly` has in every home, before they have
/// said anything: the problem, and the last copy.
fn the_two(hub: &Hub) -> Result<(String, String), TestError> {
    let one = |domain: &str, unique_id: &str, name: &str| {
        let entity = NewEntity {
            platform: "backup".to_owned(),
            unique_id: unique_id.to_owned(),
            domain: domain.to_owned(),
            name: name.to_owned(),
            device: None,
        };
        hub.home.add_entity(entity, None)
    };
    let last = one("sensor", "last", "Last backup")?;
    let problem = one("binary_sensor", "problem", "Backup problem")?;
    Ok((problem, last))
}

/// Something is wrong (`kind`), or nothing is.
fn wrong(hub: &Hub, problem: &str, kind: Option<&str>) -> TestResult {
    let state = if kind.is_some() { "on" } else { "off" };
    let attributes = json!({ "device_class": "problem", "kind": kind });
    hub.report(problem, state, attributes)
}

fn made(hub: &Hub, last: &str) -> TestResult {
    let attributes = json!({ "device_class": "timestamp", "size": 4096 });
    hub.report(last, "2026-12-24T02:17:00+00:00", attributes)
}

/// The page of the home, and whether `words` are on it.
async fn says(browser: &mut Browser, words: Words, lang: Lang) -> Result<bool, TestError> {
    let page = browser.get("/").await?;
    assert_eq!(page.status, 200, "{page:?}");
    Ok(page.body.contains(words.text(lang)))
}

/// The home has nothing to say before there is a copy or something wrong. It says
/// both in the language of the reader, at the end of the page.
#[tokio::test]
async fn the_page_of_the_home_says_how_its_copies_are() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (problem, last) = the_two(&hub)?;
    for (language, lang) in [("tr", Lang::Tr), ("de", Lang::De), ("en", Lang::En)] {
        let mut browser = hub.signed_in(language).await?;
        for nothing in ["unknown", "off"] {
            hub.report(&problem, nothing, json!({ "device_class": "problem" }))?;
            hub.report(&last, "unknown", json!({ "device_class": "timestamp" }))?;
            assert!(!says(&mut browser, words::BACKUP, lang).await?);
            assert!(!says(&mut browser, words::LAST_BACKUP, lang).await?);
        }

        wrong(&hub, &problem, Some("no_place"))?;
        let page = browser.get("/").await?.body;
        let (before, about) = page
            .split_once(words::BACKUP.text(lang))
            .ok_or("nothing about the copies")?;
        // The first lamp is still the first thing that this page is about.
        assert!(before.contains(Phrase::EmptyHome.text(lang)), "{before}");
        assert!(about.contains(words::BACKUP_PROBLEM.text(lang)));
        assert!(
            about.contains("sudo cave-home backup /media/stick"),
            "{about}"
        );
        assert!(!about.contains(words::LAST_BACKUP.text(lang)));

        made(&hub, &last)?;
        wrong(&hub, &problem, Some("not_there"))?;
        assert!(says(&mut browser, words::BACKUP_NOT_THERE, lang).await?);
        assert!(says(&mut browser, words::LAST_BACKUP, lang).await?);

        wrong(&hub, &problem, None)?;
        assert!(!says(&mut browser, words::BACKUP_PROBLEM, lang).await?);
        assert!(says(&mut browser, words::LAST_BACKUP, lang).await?);
    }
    hub.stop().await
}

/// Something of another platform with the same names is a device like all others.
#[tokio::test]
async fn only_the_home_itself_says_something_about_the_home() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let sensor = hub.add("sensor", "Last backup", Some(("12", json!({}))))?;
    let mut browser = hub.signed_in("de").await?;
    let page = browser.get("/").await?.body;
    assert!(page.contains(&format!("data-entity=\"{sensor}\"")));
    assert!(page.contains("Last backup"), "{page}");
    assert!(!page.contains(words::BACKUP.text(Lang::De)));
    hub.stop().await
}

/// Open the stream of the page of the home, up to the sign of life at its
/// beginning.
async fn listen(hub: &Hub, browser: &Browser) -> Result<Client, TestError> {
    let mut client = hub.client().await?;
    let request = browser.head("GET /events") + "Accept: text/event-stream\r\n\r\n";
    client.send(request).await?;
    assert_eq!(client.head().await?.status, 200);
    assert_eq!(client.part().await?.as_deref(), Some(STILL_THERE));
    Ok(client)
}

/// What is said comes and goes, so that an open page has to be loaded again.
#[tokio::test]
async fn an_open_page_hears_that_something_is_wrong() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (problem, last) = the_two(&hub)?;
    let browser = hub.signed_in("en").await?;
    let mut stream = listen(&hub, &browser).await?;
    wrong(&hub, &problem, Some("no_place"))?;
    assert_eq!(stream.part().await?.as_deref(), Some(HOME_CHANGED));
    let mut stream = listen(&hub, &browser).await?;
    made(&hub, &last)?;
    assert_eq!(stream.part().await?.as_deref(), Some(HOME_CHANGED));
    hub.stop().await
}

/// Give the entity `id` the name `name` and the room `room`, on its page.
async fn save(browser: &mut Browser, id: &str, name: &str, room: &str) -> TestResult {
    let page = format!("/device/{id}");
    let token = browser.get(&page).await?.token()?;
    let fields = [
        ("action", "rename"),
        ("token", &*token),
        ("name", name),
        ("room", room),
        ("new-room", ""),
    ];
    let answer = browser.post(&page, &fields).await?;
    assert_eq!(answer.leads_to(), Some(&*page), "{answer:?}");
    Ok(())
}

/// Somebody may want it in a room. It is a device there like all others, and still
/// has its name in the language of whoever looks.
#[tokio::test]
async fn it_may_have_a_room_and_a_name() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (_, last) = the_two(&hub)?;
    made(&hub, &last)?;
    let study = hub.home.areas().create("Study")?.id;
    let name = |id: &str| hub.home.entities().get(id).and_then(|entity| entity.name);

    let mut german = hub.signed_in("de").await?;
    let page = german.get(&format!("/device/{last}")).await?.body;
    assert!(page.contains("value=\"Letzte Sicherung\""), "{page}");
    // The field comes back as the page had it.
    save(&mut german, &last, "Letzte Sicherung", &study).await?;
    assert_eq!(name(&last), None);
    let page = german.get("/").await?.body;
    assert!(page.contains("Letzte Sicherung"), "{page}");
    assert!(!page.contains(words::BACKUP.text(Lang::De)), "{page}");

    let mut turkish = hub.signed_in("tr").await?;
    let room = format!("/room/{study}");
    assert!(turkish.get(&room).await?.body.contains("Son yedek"));
    save(&mut turkish, &last, "Bellek", &study).await?;
    assert_eq!(name(&last).as_deref(), Some("Bellek"));
    assert!(german.get(&room).await?.body.contains("Bellek"));
    // And back to the name of its own.
    save(&mut german, &last, "Letzte Sicherung", "").await?;
    assert_eq!(name(&last), None);
    let page = turkish.get("/").await?.body;
    let (_, about) = page
        .split_once(words::BACKUP.text(Lang::Tr))
        .ok_or("nothing about the copies")?;
    assert!(about.contains("Son yedek"), "{about}");
    hub.stop().await
}
