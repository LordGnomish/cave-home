// SPDX-License-Identifier: Apache-2.0
//! Signing out, here or everywhere.

use crate::client::{Answer, Browser, Client};
use crate::device_page::is_about;
use crate::serving::has_headers;
use crate::support::{Hub, Scratch, TestError, TestResult};
use cave_home_portal::label::Lang;
use cave_home_portal::live::STILL_THERE;
use cave_home_portal::page::Problem;
use cave_home_portal::serving::PAGE_HEADERS;
use cave_home_portal::words;

/// Whether somebody with the cookies of `browser` sees the home.
async fn is_in(browser: &Browser) -> Result<bool, TestError> {
    Ok(browser.clone().get("/").await?.status == 200)
}

/// Press one of the two buttons.
async fn sign_out(browser: &mut Browser, word: &str) -> Result<Answer, TestError> {
    let token = browser.get("/sign-out").await?.token()?;
    let fields = [("action", word), ("token", &*token)];
    browser.post("/sign-out", &fields).await
}

/// An open page of `browser`.
async fn open_page(hub: &Hub, browser: &Browser) -> Result<Client, TestError> {
    let mut stream = Client::connect(hub.address).await?;
    let request = browser.head("GET /events") + "\r\n";
    stream.send(request).await?;
    assert_eq!(stream.head().await?.status, 200);
    assert_eq!(stream.part().await?.as_deref(), Some(STILL_THERE));
    Ok(stream)
}

#[tokio::test]
async fn somebody_signs_out_and_the_others_stay() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.signed_in("en").await?;
    let other = hub.signed_in("en").await?;
    let before = browser.clone();
    let mut stream = open_page(&hub, &browser).await?;
    let page = browser.get("/sign-out").await?;
    assert_eq!(page.status, 200);
    has_headers(&page, PAGE_HEADERS);
    assert!(page.body.contains(words::SIGN_OUT_NOTE.text(Lang::En)));

    let answer = sign_out(&mut browser, "here").await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"), "{answer:?}");
    // The browser forgets the cookie.
    assert_eq!(
        answer.header("set-cookie"),
        Some("cave-home-session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
    );
    // And whoever has kept it is not in with it.
    assert!(!is_in(&before).await?);
    assert!(is_in(&other).await?);
    assert_eq!(stream.part().await?, None, "its pages hear nothing more");
    hub.stop().await
}

#[tokio::test]
async fn somebody_signs_everybody_out() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.signed_in("en").await?;
    let others = [hub.signed_in("en").await?, hub.signed_in("tr").await?];
    let before = browser.clone();
    let mut streams = Vec::new();
    for one in others.iter().chain([&browser]) {
        streams.push(open_page(&hub, one).await?);
    }
    let answer = sign_out(&mut browser, "everywhere").await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"), "{answer:?}");
    for mut stream in streams {
        assert_eq!(stream.part().await?, None);
    }
    for one in others.iter().chain([&before]) {
        assert!(!is_in(one).await?);
    }
    // Whoever knows the password is in again, and the pages work.
    let again = hub.signed_in("en").await?;
    open_page(&hub, &again).await?;
    // Nobody is in again after a restart.
    hub.stop().await?;
    let hub = Hub::start(folder.path()).await?;
    let mut there = hub.browser("en");
    for (one, sees_it) in others
        .iter()
        .map(|one| (one, false))
        .chain([(&again, true)])
    {
        there.cookies.clone_from(&one.cookies);
        assert_eq!(is_in(&there).await?, sees_it);
    }
    hub.stop().await
}

#[tokio::test]
async fn nobody_is_signed_out_by_a_page_of_somebody_else() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    let everywhere = ("action", "everywhere");
    // Without the token, with that of another browser, from another page, and
    // for nothing the page offers.
    let mut other = hub.signed_in("en").await?;
    let of_the_other = other.get("/sign-out").await?.token()?;
    for fields in [
        &[everywhere][..],
        &[everywhere, ("token", &of_the_other)],
        &[("action", "elsewhere"), ("token", &token)],
    ] {
        let answer = browser.post("/sign-out", fields).await?;
        is_about(&answer, Problem::OldPage, words::OLD_PAGE);
    }
    let request = browser.form(
        "/sign-out",
        "http://192.0.2.1",
        &[everywhere, ("token", &token)],
    );
    is_about(
        &browser.ask(&request).await?,
        Problem::OldPage,
        words::OLD_PAGE,
    );
    assert!(is_in(&browser).await?);
    assert!(is_in(&other).await?);
    // Whoever is not in has nothing to sign out from.
    let mut visitor = hub.browser("en");
    assert_eq!(visitor.get("/sign-out").await?.leads_to(), Some("/sign-in"));
    let answer = visitor.post("/sign-out", &[everywhere]).await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"));
    assert!(is_in(&browser).await?);
    hub.stop().await
}
