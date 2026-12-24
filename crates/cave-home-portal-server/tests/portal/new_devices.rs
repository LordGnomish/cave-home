// SPDX-License-Identifier: Apache-2.0
//! The page about what the hub has found.

use crate::serving::has_headers;
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_portal::label::Lang;
use cave_home_portal::newcomer::{Needs, NewDevice, Search, Sort};
use cave_home_portal::page::Problem;
use cave_home_portal::serving::{NEW_DEVICES, PAGE_HEADERS};
use cave_home_portal::words;
use cave_home_portal_server::{NewDevices, NotAdded};
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

/// One that somebody can add.
fn bridge() -> NewDevice {
    NewDevice {
        id: "hue_bridge:1".to_owned(),
        sort: Sort::HueBridge,
        name: Some("Ding-1".to_owned()),
        needs: Needs::Button,
        can_be_added: true,
    }
}

/// A home that has found the bridge, and what somebody wants to add there. The
/// answer is what `add` says.
async fn adding(
    folder: &Scratch,
    add: fn() -> Result<(), NotAdded>,
) -> Result<(Hub, UnboundedReceiver<String>), TestError> {
    let (sender, wanted) = unbounded_channel();
    let look = NewDevices::new(|| Ok(Search::Found(vec![bridge()])));
    let look = look.adding(move |id| {
        let _ = sender.send(id);
        Box::pin(async move { add() })
    });
    Ok((Hub::start_finding(folder.path(), look).await?, wanted))
}

const DONE: fn() -> Result<(), NotAdded> = || Ok(());

#[tokio::test]
async fn somebody_adds_a_device_and_the_page_says_so_once() -> TestResult {
    let folder = Scratch::new()?;
    let (hub, mut wanted) = adding(&folder, DONE).await?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get(NEW_DEVICES).await?.token()?;
    let fields = [
        ("entity", "hue_bridge:1"),
        ("action", "add"),
        ("token", &*token),
    ];
    let answer = browser.post(NEW_DEVICES, &fields).await?;
    assert_eq!(answer.leads_to(), Some(NEW_DEVICES), "{answer:?}");
    assert_eq!(wanted.recv().await.as_deref(), Some("hue_bridge:1"));
    let added = words::ADDED.text(Lang::En);
    assert!(browser.get(NEW_DEVICES).await?.body.contains(added));
    assert!(!browser.get(NEW_DEVICES).await?.body.contains(added));
    hub.stop().await
}

/// The home takes nothing in that nobody who lives there has asked for.
#[tokio::test]
async fn only_a_form_of_the_page_adds_something() -> TestResult {
    let folder = Scratch::new()?;
    let (hub, mut wanted) = adding(&folder, DONE).await?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get(NEW_DEVICES).await?.token()?;
    let device = ("entity", "hue_bridge:1");
    let old = words::OLD_PAGE.text(Lang::En);
    for fields in [
        vec![device, ("action", "add")],
        vec![device, ("action", "add"), ("token", "another")],
        vec![device, ("action", "turn_on"), ("token", &*token)],
        vec![("action", "add"), ("token", &*token)],
    ] {
        let answer = browser.post(NEW_DEVICES, &fields).await?;
        assert_eq!(answer.leads_to(), Some(NEW_DEVICES), "{fields:?}");
        let page = browser.get(NEW_DEVICES).await?;
        assert!(page.body.contains(old), "{fields:?}");
    }
    // From a page of somebody else.
    let fields = [device, ("action", "add"), ("token", &*token)];
    let form = browser.form(NEW_DEVICES, "http://example.org", &fields);
    let answer = browser.ask(&form).await?;
    assert_eq!(answer.leads_to(), Some(NEW_DEVICES), "{answer:?}");
    // And without a sign-in.
    let answer = hub.browser("en").post(NEW_DEVICES, &fields).await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"), "{answer:?}");
    assert!(wanted.try_recv().is_err());
    hub.stop().await
}

#[tokio::test]
async fn a_device_that_was_not_added_says_why() -> TestResult {
    let folder = Scratch::new()?;
    let not_pressed: fn() -> Result<(), NotAdded> = || {
        Err(NotAdded {
            problem: Problem::NotPressed,
            reason: Some("nobody has pressed it".to_owned()),
        })
    };
    let (hub, _wanted) = adding(&folder, not_pressed).await?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get(NEW_DEVICES).await?.token()?;
    let fields = [
        ("entity", "hue_bridge:1"),
        ("action", "add"),
        ("token", &*token),
    ];
    browser.post(NEW_DEVICES, &fields).await?;
    let page = browser.get(NEW_DEVICES).await?;
    assert!(page.body.contains(words::NOT_PRESSED.text(Lang::En)));
    assert!(!page.body.contains(words::ADDED.text(Lang::En)));
    let lines = hub.lines.all();
    let line = lines.last().ok_or("no line")?;
    assert!(line.contains("nobody has pressed it"), "{line}");
    hub.stop().await
}

#[tokio::test]
async fn whoever_lives_there_sees_what_is_new_at_that_moment() -> TestResult {
    let folder = Scratch::new()?;
    let is_there = Arc::new(AtomicBool::new(false));
    let found = is_there.clone();
    let look = NewDevices::new(move || {
        let bridge = bridge();
        let is_there = found.load(Ordering::Relaxed);
        Ok(Search::Found(
            is_there.then_some(bridge).into_iter().collect(),
        ))
    });
    let hub = Hub::start_finding(folder.path(), look).await?;
    let mut browser = hub.signed_in("de").await?;
    let page = browser.get(NEW_DEVICES).await?;
    assert_eq!(page.status, 200);
    has_headers(&page, PAGE_HEADERS);
    assert!(page.body.contains(words::NOTHING_NEW.text(Lang::De)));
    is_there.store(true, Ordering::Relaxed);
    let page = browser.get(NEW_DEVICES).await?;
    assert!(page.body.contains("Ding-1"));
    assert!(page.body.contains(words::NEEDS_THE_BUTTON.text(Lang::De)));
    hub.stop().await
}

/// What is in a home is for those who live there. Nobody looks for anybody else.
#[tokio::test]
async fn nobody_else_sees_it() -> TestResult {
    let folder = Scratch::new()?;
    let count = Arc::new(AtomicU32::new(0));
    let looked = count.clone();
    let look = NewDevices::new(move || {
        looked.fetch_add(1, Ordering::Relaxed);
        Ok(Search::NotYet)
    });
    let hub = Hub::start_finding(folder.path(), look).await?;
    let answer = hub.browser("en").get(NEW_DEVICES).await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"), "{answer:?}");
    assert_eq!(count.load(Ordering::Relaxed), 0);
    hub.stop().await
}

#[tokio::test]
async fn a_list_that_cannot_be_read_is_a_problem_of_the_hub() -> TestResult {
    let folder = Scratch::new()?;
    let look = NewDevices::new(|| Err(io::Error::other("the list of Ding-1 is damaged")));
    let hub = Hub::start_finding(folder.path(), look).await?;
    let answer = hub.signed_in("en").await?.get(NEW_DEVICES).await?;
    assert_eq!(answer.status, Problem::Hub.status());
    assert!(!answer.body.contains("damaged"));
    let lines = hub.lines.all();
    let line = lines.last().ok_or("no line")?;
    assert!(line.contains("the list of Ding-1 is damaged"), "{line}");
    hub.stop().await
}

#[tokio::test]
async fn a_home_that_nobody_told_looks_for_nothing() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let page = hub.signed_in("de").await?.get(NEW_DEVICES).await?;
    assert_eq!(page.status, 200);
    assert!(page.body.contains(words::DOES_NOT_LOOK.text(Lang::De)));
    hub.stop().await
}
