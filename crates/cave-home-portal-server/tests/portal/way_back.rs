// SPDX-License-Identifier: Apache-2.0
//! A form that leads to nothing, in a browser that has sent it by itself and
//! shows the answer. That is one without the script, and every browser with a
//! form for a name or for signing out.
//!
//! No page is the answer: nobody could go back to it later, because a browser
//! would have to send the form once more for that. It is sent back to the page
//! the form is from, and that says once what was wrong.

use crate::actions::what;
use crate::client::{Answer, Browser, for_a_page};
use crate::device_page::{OUT_OF_REACH, is_about};
use crate::support::{Does, Hub, Scratch, TestResult};
use cave_home_portal::label::Lang;
use cave_home_portal::page::Problem;
use serde_json::json;
use std::collections::BTreeSet;

/// The browser has one cookie then, that of its session.
fn has_no_message(browser: &Browser) {
    let cookies: Vec<&String> = browser.cookies.keys().collect();
    assert_eq!(cookies, ["cave-home-session"]);
}

/// `answer` must lead back to `page`, which says once what `problem` is. Behind
/// a `#` is the part of the page the browser goes to.
async fn says_once(
    browser: &mut Browser,
    answer: &Answer,
    page: &str,
    problem: Problem,
) -> TestResult {
    assert_eq!(answer.leads_to(), Some(page), "{answer:?}");
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    assert_eq!(answer.body, "");
    let path = page.split('#').next().unwrap_or_default();
    let cookie = answer.header("set-cookie").ok_or("no message")?;
    let attributes: BTreeSet<&str> = cookie.split("; ").skip(1).collect();
    let of_the_page = format!("Path={path}");
    let expected = ["HttpOnly", "Max-Age=60", &of_the_page, "SameSite=Lax"];
    assert_eq!(attributes, BTreeSet::from(expected));

    let says = format!("role=\"alert\">{}. ", what(problem).text(Lang::En));
    let after = browser.get(path).await?;
    assert_eq!(after.status, 200, "{after:?}");
    assert!(after.body.contains(&says), "{problem:?}: {after:?}");
    has_no_message(browser);
    let again = browser.get(path).await?;
    assert_eq!(again.status, 200);
    assert!(!again.body.contains("role=\"alert\""), "{again:?}");
    Ok(())
}

#[tokio::test]
async fn a_button_that_did_nothing_leads_back_to_its_page() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let (gone, _) = hub.add_switched("light", "Gone", "off", Does::Nothing(&OUT_OF_REACH))?;
    let (lamp, _) = hub.add_switched("light", "Lamp", "on", Does::AsAsked)?;
    let room = hub.home.areas().create("Küche")?.id;
    for id in [&gone, &lamp] {
        hub.home.entities().set_area(id, Some(&room))?;
    }
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    let (device, room) = (format!("/device/{gone}"), format!("/room/{room}"));
    for (forms, page) in [("/action", "/"), (&device, &device), (&room, &room)] {
        for (entity, action, token, problem) in [
            (&*gone, "turn_on", &*token, Problem::SilentDevice),
            (&gone, "turn_on", "", Problem::OldPage),
            (&lamp, "unlock", &token, Problem::OldPage),
            ("light.none", "turn_on", &token, Problem::NoDevice),
        ] {
            let fields = [("entity", entity), ("action", action), ("token", token)];
            let answer = browser.submit(forms, &fields).await?;
            says_once(&mut browser, &answer, page, problem).await?;
        }
    }
    for (forms, page) in [("/action", "/"), (&room, &room)] {
        let fields = [("action", "lights_off"), ("token", &*token)];
        let answer = browser.submit(forms, &fields).await?;
        says_once(&mut browser, &answer, page, Problem::NotAll).await?;
    }
    // One that comes from another page does nothing either.
    hub.report(&lamp, "on", json!({}))?;
    let fields = [
        ("entity", &*lamp),
        ("action", "turn_off"),
        ("token", &*token),
    ];
    let request = for_a_page(&browser.form(&room, "http://192.0.2.1", &fields));
    let answer = browser.ask(&request).await?;
    says_once(&mut browser, &answer, &room, Problem::OldPage).await?;
    assert!(hub.home.states().is_state(&lamp, "on"));
    // And one that has done what it should has nothing to say.
    let answer = browser.submit(&room, &fields).await?;
    assert_eq!(answer.leads_to(), Some(&*room));
    assert_eq!(answer.header("set-cookie"), None);
    hub.stop().await
}

/// The browser goes to the form, which is open.
#[tokio::test]
async fn a_name_that_cannot_be_used_leads_back_to_its_form() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    for room in ["Hall", "Kitchen"] {
        hub.home.areas().create(room)?;
    }
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/").await?.token()?;
    let device = format!("/device/{lamp}");
    let cases: [(&str, &[(&str, &str)], _); 4] = [
        ("/room/hall", &[("name", "kitchen")], Problem::RoomExists),
        ("/room/hall", &[("name", "?")], Problem::RoomWithoutName),
        (
            &device,
            &[("name", "Lamp"), ("room", ""), ("new-room", "...")],
            Problem::RoomWithoutName,
        ),
        // Somebody has removed the room since the page was opened.
        (
            &device,
            &[("name", "Lamp"), ("room", "attic"), ("new-room", "")],
            Problem::NoRoom,
        ),
    ];
    for (page, fields, problem) in cases {
        let mut all = vec![("action", "rename"), ("token", &*token)];
        all.extend_from_slice(fields);
        let answer = browser.submit(page, &all).await?;
        let form = format!("{page}#names");
        says_once(&mut browser, &answer, &form, problem).await?;
    }
    hub.stop().await
}

#[tokio::test]
async fn whoever_could_not_sign_out_is_told_so() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    for fields in [
        [("action", "everywhere"), ("token", "")],
        [("action", "elsewhere"), ("token", &*token)],
    ] {
        let answer = browser.submit("/sign-out", &fields).await?;
        says_once(&mut browser, &answer, "/sign-out", Problem::OldPage).await?;
    }
    let fields = [("action", "everywhere"), ("token", &*token)];
    let request = for_a_page(&browser.form("/sign-out", "http://192.0.2.1", &fields));
    let answer = browser.ask(&request).await?;
    says_once(&mut browser, &answer, "/sign-out", Problem::OldPage).await?;
    hub.stop().await
}

/// The page itself is about something that is gone, and says that whenever
/// somebody opens it.
#[tokio::test]
async fn the_page_of_something_that_is_gone_says_so() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.signed_in("en").await?;
    let token = browser.get("/sign-out").await?.token()?;
    for (page, problem) in [
        ("/device/light.none", Problem::NoDevice),
        ("/room/none", Problem::NoRoom),
    ] {
        let fields = [
            ("action", "rename"),
            ("name", "A"),
            ("room", ""),
            ("new-room", ""),
            ("token", &*token),
        ];
        let answer = browser.submit(page, &fields).await?;
        let leads_to = answer.leads_to().ok_or("no way back")?;
        assert_eq!(leads_to.split('#').next(), Some(page));
        for _ in 0..2 {
            is_about(&browser.get(page).await?, problem, what(problem));
            has_no_message(&browser);
        }
    }
    hub.stop().await
}

/// The address of the home begins that of every other page, so a browser could
/// take what is meant for the home for all of them.
#[tokio::test]
async fn a_message_is_for_one_page_alone() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    let device = format!("/device/{lamp}");
    let says = what(Problem::OldPage).text(Lang::En);
    for (forms, page, others) in [
        ("/action", "/", [&*device, "/sign-out"]),
        (&*device, &*device, ["/", "/sign-out"]),
        ("/sign-out", "/sign-out", ["/", &*device]),
    ] {
        let answer = browser.submit(forms, &[("action", "turn_on")]).await?;
        assert_eq!(answer.leads_to(), Some(page));
        for other in others {
            let answer = browser.get(other).await?;
            assert_eq!(answer.status, 200);
            assert!(!answer.body.contains(says), "{page}: {other}");
        }
        assert!(browser.get(page).await?.body.contains(says), "{page}");
        has_no_message(&browser);
    }
    // Nor is it for somebody who has to sign in.
    browser.submit("/action", &[("action", "turn_on")]).await?;
    browser.cookies.remove("cave-home-session");
    let page = browser.get("/sign-in").await?;
    assert_eq!(page.status, 200);
    assert!(!page.body.contains("role=\"alert\""), "{page:?}");
    hub.stop().await
}

/// It sends a form without leaving its page, so nobody can go back to the
/// answer, and it needs to know what has come of it.
#[tokio::test]
async fn the_script_of_a_page_is_told_at_once() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let lamp = hub.add("light", "Lamp", Some(("on", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    let origin = format!("http://{}", hub.address);
    let device = format!("/device/{lamp}");
    for page in ["/action", &device, "/sign-out"] {
        let request = browser.form(page, &origin, &[("action", "turn_on")]);
        for accept in ["", "\r\nAccept: */*", "\r\nAccept: text/plain"] {
            let request = request.replacen("\r\n", &format!("{accept}\r\n"), 1);
            let answer = browser.ask(&request).await?;
            is_about(&answer, Problem::OldPage, what(Problem::OldPage));
            has_no_message(&browser);
        }
    }
    hub.stop().await
}
