// SPDX-License-Identifier: Apache-2.0
//! The page about what the hub has found.

use crate::serving::has_headers;
use crate::support::{Hub, Scratch, TestResult};
use cave_home_portal::label::Lang;
use cave_home_portal::newcomer::{Needs, NewDevice, Search, Sort};
use cave_home_portal::page::Problem;
use cave_home_portal::serving::{NEW_DEVICES, PAGE_HEADERS};
use cave_home_portal::words;
use cave_home_portal_server::NewDevices;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

#[tokio::test]
async fn whoever_lives_there_sees_what_is_new_at_that_moment() -> TestResult {
    let folder = Scratch::new()?;
    let is_there = Arc::new(AtomicBool::new(false));
    let found = is_there.clone();
    let look = NewDevices::new(move || {
        let bridge = NewDevice {
            sort: Sort::HueBridge,
            name: Some("Ding-1".to_owned()),
            needs: Needs::Button,
        };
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
