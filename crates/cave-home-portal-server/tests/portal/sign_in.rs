// SPDX-License-Identifier: Apache-2.0
//! Signing in: who gets in, what they get for it, and what everybody else
//! sees.

use crate::client::{Answer, Browser, Client};
use crate::serving::has_headers;
use crate::support::{Hub, Scratch, TestError, TestResult, within};
use cave_home_portal::label::Lang;
use cave_home_portal::serving::PAGE_HEADERS;
use cave_home_portal::words;
use serde_json::json;
use std::collections::BTreeSet;
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::os::unix::fs::PermissionsExt;
use tokio::time::Instant;

const COOKIE: &str = "cave-home-session";

/// Tells the page for signing in what it has to say.
const MESSAGE: &str = "cave-home-message";

/// The most connections of one address. The home has twice as many.
const OF_ONE_ADDRESS: usize = 64;

/// The value of the one cookie `browser` has.
fn cookie(browser: &Browser) -> Result<String, TestError> {
    assert_eq!(browser.cookies.len(), 1, "{:?}", browser.cookies);
    let cookie = browser.cookies.get(COOKIE).ok_or("no such cookie")?;
    Ok(cookie.clone())
}

/// What follows the value of the cookie that comes with `answer`.
fn attributes(answer: &Answer) -> Result<BTreeSet<String>, TestError> {
    let cookie = answer.header("set-cookie").ok_or("no cookie")?;
    let attributes = cookie.split(';').skip(1);
    Ok(attributes.map(|one| one.trim().to_owned()).collect())
}

/// What the page for signing in is told to say by `answer`.
fn message(answer: &Answer) -> Option<&str> {
    let cookie = answer.header("set-cookie")?.strip_prefix(MESSAGE)?;
    cookie.strip_prefix('=')?.split(';').next()
}

fn is_the_page_for_signing_in(answer: &Answer, lang: Lang) {
    has_headers(answer, PAGE_HEADERS);
    let heading = format!("<h1>{}</h1>", words::SIGN_IN.text(lang));
    assert!(answer.body.contains(&heading), "{}", answer.body);
}

#[tokio::test]
async fn nobody_sees_anything_of_the_home_without_signing_in() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    hub.add("light", "Leselampe", Some(("on", json!({}))))?;
    let mut browser = hub.browser("de");
    let answers = [
        browser.get("/").await?,
        browser.get("/events").await?,
        browser
            .post("/action", &[("entity", "light.leselampe")])
            .await?,
    ];
    for answer in answers {
        assert_eq!(answer.leads_to(), Some("/sign-in"), "{answer:?}");
        assert_eq!(answer.header("cache-control"), Some("no-store"));
        assert_eq!(answer.body, "");
        assert_eq!(answer.header("set-cookie"), None);
    }
    let answer = browser.get("/sign-in").await?;
    assert_eq!(answer.status, 200);
    is_the_page_for_signing_in(&answer, Lang::De);
    assert!(!answer.body.contains("Leselampe"));
    hub.stop().await
}

#[tokio::test]
async fn whoever_signs_in_with_the_name_and_the_password_sees_the_home() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    hub.add("light", "Okuma lambası", Some(("on", json!({}))))?;
    let mut browser = hub.browser("tr");
    let answer = browser.try_to_sign_in("family", &hub.password).await?;
    assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    let expected = ["HttpOnly", "Max-Age=34560000", "Path=/", "SameSite=Lax"];
    assert_eq!(attributes(&answer)?, expected.map(str::to_owned).into());

    let page = browser.get("/").await?;
    assert_eq!(page.status, 200);
    has_headers(&page, PAGE_HEADERS);
    assert!(page.body.contains("<html lang=\"tr-TR\">"), "{}", page.body);
    assert!(page.body.contains("Okuma lambası"), "{}", page.body);
    hub.stop().await
}

/// The cookie is what lets a browser in, so nobody can guess it, a page does
/// not show it, and nothing on a page leads to it.
#[tokio::test]
async fn a_cookie_is_random_and_its_page_shows_something_else() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    hub.add("switch", "Fan", Some(("on", json!({}))))?;
    let mut seen = BTreeSet::new();
    for _ in 0..10 {
        let mut browser = hub.browser("en");
        let entrance = browser.get("/sign-in").await?;
        let expected = ["HttpOnly", "Path=/", "SameSite=Lax"];
        assert_eq!(attributes(&entrance)?, expected.map(str::to_owned).into());
        let before = cookie(&browser)?;
        browser.try_to_sign_in("family", &hub.password).await?;
        let page = browser.get("/").await?;
        let after = cookie(&browser)?;
        for (answer, cookie) in [(&entrance, &before), (&page, &after)] {
            assert!(!answer.body.contains(cookie.as_str()));
            let token = answer.token()?;
            for value in [cookie, &token] {
                // 256 bits, four in each digit.
                assert_eq!(value.len(), 64, "{value}");
                assert!(value.bytes().all(|digit| digit.is_ascii_hexdigit()));
                assert!(seen.insert(value.clone()), "{value} came twice");
            }
        }
    }
    hub.stop().await
}

/// A cookie that somebody has put into a browser beforehand is worth nothing
/// after its owner has signed in.
#[tokio::test]
async fn the_cookie_from_before_the_sign_in_never_opens_the_home() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.browser("en");
    browser.get("/sign-in").await?;
    let mut other = browser.clone();
    let answer = browser.try_to_sign_in("family", &hub.password).await?;
    assert_eq!(answer.leads_to(), Some("/"));
    assert_eq!(browser.get("/").await?.status, 200);
    assert_eq!(other.get("/").await?.leads_to(), Some("/sign-in"));
    hub.stop().await
}

#[tokio::test]
async fn every_wrong_password_is_answered_alike() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let nearly = {
        let mut nearly = hub.password.clone();
        let last = if nearly.ends_with('a') { "c" } else { "a" };
        nearly.replace_range(nearly.len() - 1.., last);
        nearly
    };
    let mut answers = Vec::new();
    for (name, password) in [
        ("family", &*nearly),
        ("family", "acde-fhjk-mnp"),
        ("family", ""),
        ("Ayşe \"<b>&+%", &*nearly),
    ] {
        let mut browser = hub.browser("en");
        let mut answer = browser.try_to_sign_in(name, password).await?;
        assert_eq!(answer.leads_to(), Some("/sign-in"), "{name} {password}");
        assert_eq!(answer.header("cache-control"), Some("no-store"));
        assert_eq!(answer.body, "");
        let page = browser.get("/sign-in").await?;
        assert_eq!(page.status, 200);
        is_the_page_for_signing_in(&page, Lang::En);
        let says = words::WRONG_ENTRY.text(Lang::En);
        assert!(page.body.contains(says), "{}", page.body);
        assert!(page.body.contains("value=\"family\""), "{}", page.body);
        assert_eq!(browser.get("/").await?.leads_to(), Some("/sign-in"));
        // So nothing of what somebody has typed is in one of them.
        answer.headers.retain(|(name, _)| name != "date");
        answers.push((answer.headers, page.body.replace(&page.token()?, "")));
    }
    assert!(answers.iter().all(|one| *one == answers[0]), "{answers:?}");
    hub.stop().await
}

/// The page is not the answer to the form: a browser could not go back to that
/// without sending the password once more, and shows an error of its own. It
/// is the page for signing in, which says it once and is as before then.
#[tokio::test]
async fn the_page_for_signing_in_says_once_that_a_password_was_wrong() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.browser("de");
    let before = browser.get("/sign-in").await?;
    let answer = browser.try_to_sign_in("family", "please").await?;
    let expected = ["HttpOnly", "Max-Age=60", "Path=/sign-in", "SameSite=Lax"];
    assert_eq!(attributes(&answer)?, expected.map(str::to_owned).into());
    // No other page is concerned.
    assert!(!browser.head("GET /").contains(MESSAGE));

    let says = words::WRONG_ENTRY.text(Lang::De);
    let page = browser.get("/sign-in").await?;
    assert!(page.body.contains(says), "{}", page.body);
    let page = browser.get("/sign-in").await?;
    assert_eq!(page.body, before.body);
    assert_eq!(page.header("set-cookie"), None);
    assert_eq!(browser.cookies.get(MESSAGE), None);

    // Whoever gets in then and goes back to one of these is led home.
    browser.try_to_sign_in("family", &hub.password).await?;
    assert_eq!(browser.get("/sign-in").await?.leads_to(), Some("/"));
    hub.stop().await
}

/// The browser was closed and opened again before the page came. It has lost
/// the cookie of a visitor then, and needs both: a new one, and none for the
/// message.
#[tokio::test]
async fn a_page_with_a_message_works_in_a_browser_that_has_nothing_else() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.browser("en");
    browser.try_to_sign_in("family", "please").await?;
    assert_eq!(
        browser.cookies.remove(COOKIE).map(|cookie| cookie.len()),
        Some(64)
    );
    let page = browser.get("/sign-in").await?;
    assert!(page.body.contains(words::WRONG_ENTRY.text(Lang::En)));
    let token = page.token()?;
    assert_eq!(browser.cookies.get(MESSAGE), None);
    let fields = [
        ("token", &*token),
        ("name", ""),
        ("password", &hub.password),
    ];
    let answer = browser.post("/sign-in", &fields).await?;
    assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    hub.stop().await
}

/// There is one sign-in for everybody, and the page has its name already.
/// Whoever types their own, or the one that is there with the capital letters
/// of another alphabet, is as right.
#[tokio::test]
async fn it_makes_no_difference_which_name_somebody_types() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let page = hub.browser("tr").get("/sign-in").await?.body;
    assert!(page.contains("value=\"family\""), "{page}");
    for name in ["family", "Ayşe", "FAMİLY", "famıly", "home", ""] {
        let mut browser = hub.browser("tr");
        let answer = browser.try_to_sign_in(name, &hub.password).await?;
        assert_eq!(answer.leads_to(), Some("/"), "{name:?}");
    }
    hub.stop().await
}

/// A phone writes the first letter large, puts a blank behind a word it knows,
/// and has the dash on another page of its keyboard.
#[tokio::test]
async fn it_makes_no_difference_how_a_phone_writes_it() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let plain = hub.password.replace('-', "");
    for (name, password) in [
        ("Family ", hub.password.clone()),
        ("family", plain.clone()),
        ("FAMILY", plain.to_ascii_uppercase()),
        ("family", format!(" {} ", hub.password.replace('-', " "))),
        ("family", hub.password.replace('-', "–")),
    ] {
        let mut browser = hub.browser("en");
        let answer = browser.try_to_sign_in(name, &password).await?;
        assert_eq!(answer.leads_to(), Some("/"), "{name:?} {password:?}");
    }
    hub.stop().await
}

/// Somebody has written another name into the file, and a password that the
/// family can keep in mind. A phone writes that in its own way as well, and on a
/// Turkish keyboard there are two letters i, each with a capital of its own.
#[tokio::test]
async fn a_family_can_sign_in_with_a_password_of_its_own() -> TestResult {
    let folder = Scratch::new()?;
    let file = folder.path().join("portal-sign-in.txt");
    let own = "İki kırmızı bisiklet, 1 Çan";
    fs::write(&file, format!("name: Ev \"<Şirin>\"\npassword: {own}\n"))?;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    let hub = Hub::start(folder.path()).await?;
    let its_name = "value=\"Ev &quot;&lt;Şirin&gt;&quot;\"";
    let mut browser = hub.browser("tr");
    let page = browser.get("/sign-in").await?.body;
    assert!(page.contains(its_name), "{page}");

    // Another word is another password.
    for password in [
        "",
        "–",
        "iki kirmizi bisiklet 1 can",
        "iki yeşil bisiklet, 1 çan",
    ] {
        let answer = browser.try_to_sign_in("family", password).await?;
        assert_eq!(answer.leads_to(), Some("/sign-in"), "{password:?}");
        let page = browser.get("/sign-in").await?.body;
        assert!(page.contains(its_name), "{page}");
    }
    for password in [
        own,
        "iki kırmızı bisiklet, 1 çan",
        "Iki Kirmizi Bisiklet, 1 Çan ",
        "İKİ KIRMIZI – BİSİKLET,1ÇAN",
    ] {
        let mut browser = hub.browser("tr");
        let answer = browser.try_to_sign_in("", password).await?;
        assert_eq!(answer.leads_to(), Some("/"), "{password:?}");
    }

    // A browser that keeps no cookies has the page as the answer to the form.
    let answer = hub.browser("tr").post("/sign-in", &[]).await?;
    assert_eq!(answer.status, 403);
    assert!(answer.body.contains(its_name), "{}", answer.body);
    hub.stop().await
}

/// What the browser has sent says why it was not the form of its page. With
/// the cookie it can be sent back to a page that says so. Without one nothing
/// could be said there, so the answer says it.
#[tokio::test]
async fn a_form_without_the_token_of_its_page_is_not_looked_at() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut other = hub.browser("en");
    let token = other.get("/sign-in").await?.token()?;
    let fields = [("name", "family"), ("password", &*hub.password)];
    let with_token = |token| [fields[0], fields[1], ("token", token)];

    let mut browser = hub.browser("en");
    browser.get("/sign-in").await?;
    for form in [&fields[..], &with_token(""), &with_token(&token)] {
        let answer = browser.post("/sign-in", form).await?;
        assert_eq!(answer.leads_to(), Some("/sign-in"), "{answer:?}");
        assert_eq!(message(&answer), Some("failed"));
        let page = browser.get("/sign-in").await?;
        is_the_page_for_signing_in(&page, Lang::En);
        let says = words::FAILED.text(Lang::En);
        assert!(page.body.contains(says), "{}", page.body);
    }
    let mut without_cookie = hub.browser("en");
    let answer = without_cookie.post("/sign-in", &with_token(&token)).await?;
    assert_eq!(answer.status, 403);
    is_the_page_for_signing_in(&answer, Lang::En);
    let says = words::NO_COOKIE_ENTRY.text(Lang::En);
    assert!(answer.body.contains(says), "{}", answer.body);

    // Each of the pages that came instead has a form that works.
    let right = [("password", &*hub.password), ("token", &answer.token()?)];
    let answer = without_cookie.post("/sign-in", &right).await?;
    assert_eq!(answer.leads_to(), Some("/"));
    let answer = browser.try_to_sign_in("family", &hub.password).await?;
    assert_eq!(answer.leads_to(), Some("/"));
    hub.stop().await
}

/// What a browser says about where a form comes from has to be the home. A
/// form of another site comes without the cookie of its reader, so the answer
/// must not bring a new one: the reader would be signed out by it.
#[tokio::test]
async fn a_form_of_another_page_is_not_looked_at_and_changes_nothing() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.browser("en");
    let token = browser.get("/sign-in").await?.token()?;
    let fields = [
        ("name", "family"),
        ("password", &*hub.password),
        ("token", &*token),
    ];
    let home = format!("http://{}", hub.address);
    let of_another_port = "http://127.0.0.1:1".to_owned();
    for (origin, site) in [
        ("http://example.com", None),
        ("null", None),
        ("", None),
        (&*of_another_port, None),
        (&*format!("{home}.example.com"), None),
        (&*format!("ftp://{}", hub.address), None),
        (&*home, Some("cross-site")),
        (&*home, Some("same-site")),
    ] {
        for mut sender in [browser.clone(), hub.browser("en")] {
            let mut request = sender.form("/sign-in", origin, &fields);
            if let Some(site) = site {
                let header = format!("\r\nSec-Fetch-Site: {site}\r\nOrigin:");
                request = request.replacen("\r\nOrigin:", &header, 1);
            }
            let answer = sender.ask(&request).await?;
            assert_eq!(answer.leads_to(), Some("/"), "{origin} {site:?}");
            assert_eq!(answer.header("set-cookie"), None, "{origin} {site:?}");
            assert_eq!(sender.get("/").await?.leads_to(), Some("/sign-in"));
        }
    }

    // Behind a proxy with HTTPS the address begins with another word. A
    // browser says that the form is of the home itself, or nothing at all.
    let mut request = browser.form("/sign-in", &home.replace("http", "https"), &fields);
    request = request.replacen(
        "\r\nOrigin:",
        "\r\nSec-Fetch-Site: same-origin\r\nOrigin:",
        1,
    );
    assert_eq!(browser.clone().ask(&request).await?.leads_to(), Some("/"));
    let silent = browser
        .form("/sign-in", "-", &fields)
        .replacen("Origin: -\r\n", "", 1);
    assert_eq!(browser.ask(&silent).await?.leads_to(), Some("/"));
    hub.stop().await
}

/// A proxy that puts another name into `Host` makes every page of the home one
/// from elsewhere. The page cannot say more than that nobody is signed in, so
/// the log says why.
#[tokio::test]
async fn the_log_says_when_the_home_has_two_names() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.browser("en");
    let token = browser.get("/sign-in").await?.token()?;
    let fields = [("name", "family"), ("password", "?"), ("token", &*token)];
    // The home itself, and what no proxy makes of it.
    let home = format!("http://{}", hub.address);
    for origin in [&*home, "null", "ftp://example.org"] {
        let form = browser.form("/sign-in", origin, &fields);
        browser.ask(&form).await?;
    }
    let before = hub.lines.all().len();

    let long = format!("https://{}.example.org", "x".repeat(4000));
    for origin in [
        "https://home.example.org",
        "https://home.example.org",
        &long,
    ] {
        let form = browser.form("/sign-in", origin, &fields);
        assert_eq!(browser.ask(&form).await?.leads_to(), Some("/"));
    }
    let lines = hub.lines.all().split_off(before);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("https://home.example.org"), "{lines:?}");
    assert!(lines[0].contains(&hub.address.to_string()), "{lines:?}");
    hub.stop().await
}

#[tokio::test]
async fn signing_in_again_ends_what_was_before() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    hub.add("switch", "Fan", Some(("on", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    let mut before = browser.clone();
    let answer = browser.try_to_sign_in("family", &hub.password).await?;
    assert_eq!(answer.leads_to(), Some("/"));
    assert_eq!(browser.get("/").await?.status, 200);
    assert_eq!(before.get("/").await?.leads_to(), Some("/sign-in"));
    hub.stop().await
}

/// There is room for 64 browsers. For one more the session ends that was used
/// least recently.
#[tokio::test]
async fn the_browser_that_was_away_longest_makes_room_for_another() -> TestResult {
    const AT_ONCE: usize = 64;
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browsers = Vec::new();
    for _ in 0..AT_ONCE {
        browsers.push(hub.signed_in("en").await?);
    }
    assert_eq!(browsers[0].get("/").await?.status, 200);
    browsers.push(hub.signed_in("en").await?);
    for (number, browser) in browsers.iter_mut().enumerate() {
        let expected = if number == 1 { 303 } else { 200 };
        assert_eq!(browser.get("/").await?.status, expected, "{number}");
    }
    hub.stop().await
}

/// This address is what somebody keeps, or sends to the others.
#[tokio::test]
async fn the_page_for_signing_in_leads_home_for_whoever_is_in() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.browser("en");
    // The cookie of a visitor is no reason to be led home.
    for _ in 0..2 {
        assert_eq!(browser.get("/sign-in").await?.status, 200);
    }
    let mut browser = hub.signed_in("en").await?;
    let cookie = cookie(&browser)?;
    let answer = browser.get("/sign-in").await?;
    assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    assert_eq!(answer.header("set-cookie"), None);
    assert_eq!(browser.cookies.get(COOKIE), Some(&cookie));
    assert_eq!(browser.get("/").await?.status, 200);
    hub.stop().await
}

/// Somebody has two pages for signing in open, and uses one and then the
/// other. They are in already.
#[tokio::test]
async fn an_old_page_for_signing_in_leads_home_for_whoever_is_in() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.browser("en");
    let token = browser.get("/sign-in").await?.token()?;
    browser.try_to_sign_in("family", &hub.password).await?;
    let cookie = cookie(&browser)?;
    let fields = [("name", "family"), ("password", "?"), ("token", &*token)];
    let answer = browser.post("/sign-in", &fields).await?;
    assert_eq!(answer.leads_to(), Some("/"));
    assert_eq!(browser.cookies.get(COOKIE), Some(&cookie));
    assert_eq!(browser.get("/").await?.status, 200);
    hub.stop().await
}

#[tokio::test]
async fn a_cookie_that_is_no_session_is_as_good_as_none() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let good = cookie(&hub.signed_in("en").await?)?;
    let nothing = "0".repeat(64);
    let of_others = format!("{COOKIE}={nothing}; theme=\"dark; blue\"; {COOKIE}={good}; a=b");
    for (cookies, status) in [
        (format!("{COOKIE}={good}"), 200),
        // Another program on this computer has one with the same name.
        (of_others, 200),
        (format!("{COOKIE}={nothing}"), 303),
        (format!("{COOKIE}="), 303),
        (format!("{COOKIE}={}", good.to_ascii_uppercase()), 303),
        (format!("{COOKIE}={good}0"), 303),
        (format!("{COOKIE}={}", &good[..63]), 303),
        (format!("{COOKIE}2={good}"), 303),
        (COOKIE.to_owned(), 303),
        (";;;=;".to_owned(), 303),
    ] {
        let mut browser = hub.browser("en");
        let request = format!("{}Cookie: {cookies}\r\n\r\n", browser.head("GET /"));
        assert_eq!(browser.ask(&request).await?.status, status, "{cookies}");
    }
    hub.stop().await
}

#[tokio::test]
async fn after_five_wrong_tries_an_address_has_to_wait_and_no_other() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut child = hub.browser("en");
    let mut begun = Instant::now();
    for has_to_wait in [false, false, false, false, true] {
        // The pause begins later than this, with the answer to the fifth.
        begun = Instant::now();
        let answer = child.try_to_sign_in("family", "please").await?;
        assert_eq!(answer.leads_to(), Some("/sign-in"));
        // Then the page says that the next one can take longer.
        let page = child.get("/sign-in").await?.body;
        assert!(page.contains(words::WRONG_ENTRY.text(Lang::En)), "{page}");
        let slow = page.contains(words::SLOW_ENTRY.text(Lang::En));
        assert_eq!(slow, has_to_wait, "{page}");
    }
    let answer = child.try_to_sign_in("family", &hub.password);
    let waiting = async {
        let answer = answer.await?;
        let is_in = answer.leads_to() == Some("/");
        Ok::<_, TestError>((is_in, begun.elapsed().as_millis()))
    };
    let mut parent = hub.browser("en");
    parent.from = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let next_door = async {
        let answer = parent.try_to_sign_in("family", &hub.password).await?;
        let is_in = answer.leads_to() == Some("/");
        Ok::<_, TestError>((is_in, begun.elapsed().as_millis()))
    };
    let (waited, next_door) = within(async { tokio::join!(waiting, next_door) }).await?;
    let ((is_in, waited), (other_is_in, other)) = (waited?, next_door?);
    // The right password is right all the same.
    assert_eq!((is_in, other_is_in), (true, true));
    assert!(waited >= 1000, "{waited} ms");
    assert!(other < waited, "{other} ms, and {waited} ms");
    hub.stop().await
}

/// The form for signing in on the page with this `token`, sent on a connection
/// of its own. Nobody has waited for the answer.
async fn sent(
    hub: &Hub,
    browser: &Browser,
    token: &str,
    password: &str,
) -> Result<Client, TestError> {
    let origin = format!("http://{}", hub.address);
    let fields = [("token", token), ("name", "Ayşe"), ("password", password)];
    let form = browser.form("/sign-in", &origin, &fields);
    let mut client = Client::connect_from(browser.from, hub.address).await?;
    client.send(form).await?;
    Ok(client)
}

/// They wait for ten seconds each, one after the other, and each has a
/// connection. So four wait, and one more is told at once.
#[tokio::test]
async fn one_more_than_four_of_one_address_is_told_to_try_again_later() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut child = hub.browser("en");
    for _ in 0..7 {
        let answer = child.try_to_sign_in("family", "please").await?;
        assert_eq!(answer.leads_to(), Some("/sign-in"));
    }
    let token = child.get("/sign-in").await?.token()?;
    let mut waiting = Vec::new();
    for _ in 0..4 {
        waiting.push(sent(&hub, &child, &token, "please").await?);
    }
    let lines = hub.lines.all();
    // Not even the right password is looked at now.
    let mut one_more = sent(&hub, &child, &token, &hub.password).await?;
    let answer = one_more.answer().await?;
    assert_eq!(answer.leads_to(), Some("/sign-in"), "{answer:?}");
    assert_eq!(hub.lines.all(), lines, "nobody was wrong");
    // Its connection is for others.
    assert_eq!(answer.header("connection"), Some("close"));
    assert_eq!(one_more.rest().await?, "");
    assert!(!waiting[3].has_heard()?, "it did not wait");
    child.keep_cookies_of(&answer)?;
    let page = child.get("/sign-in").await?;
    is_the_page_for_signing_in(&page, Lang::En);
    let says = words::LATER_ENTRY.text(Lang::En);
    assert!(page.body.contains(says), "{}", page.body);
    assert!(page.body.contains("value=\"family\""), "{}", page.body);
    let page = child.get("/sign-in").await?;
    assert!(!page.body.contains(says), "it says so twice");
    // Another address has nothing to do with it.
    let mut parent = hub.browser("en");
    parent.from = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    let answer = parent.try_to_sign_in("family", &hub.password).await?;
    assert_eq!(answer.leads_to(), Some("/"));
    hub.stop().await
}

/// A connection that brings one password behind the other would have a place
/// among those who wait for as long as they last. A browser brings one, and
/// opens another connection in a few milliseconds.
#[tokio::test]
async fn a_connection_ends_with_a_try_that_did_not_succeed() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.browser("en");
    let token = browser.get("/sign-in").await?.token()?;
    let origin = format!("http://{}", hub.address);
    let fields = [("token", &*token), ("password", "please")];
    let mut client = hub.client().await?;
    let form = browser.form("/sign-in", &origin, &fields);
    client.send(form.repeat(10)).await?;
    let answer = client.answer().await?;
    assert_eq!(message(&answer), Some("wrong"), "{answer:?}");
    assert_eq!(client.rest().await?, "", "another one was looked at");
    hub.stop().await
}

/// Two addresses try as often at once as there are connections, and once more:
/// those are in the queue, in front of somebody who only wants to see the home.
#[tokio::test]
async fn many_tries_at_once_take_the_page_from_nobody() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut parent = hub.signed_in("en").await?;
    let mut senders = Vec::new();
    for number in [2, 3] {
        let mut sender = hub.browser("en");
        sender.from = IpAddr::V4(Ipv4Addr::new(127, 0, 0, number));
        let token = sender.get("/sign-in").await?.token()?;
        senders.push((sender, token));
    }
    let mut tries = Vec::new();
    for _ in 0..2 * OF_ONE_ADDRESS {
        for (sender, token) in &senders {
            tries.push(sent(&hub, sender, token, "please").await?);
        }
    }
    assert_eq!(parent.get("/").await?.status, 200);
    // The first one was looked at, and the last one was not.
    assert_eq!(message(&tries[0].answer().await?), Some("wrong"));
    let last = tries.last_mut().ok_or("nobody has tried")?;
    assert_eq!(message(&last.answer().await?), Some("later"));
    hub.stop().await
}

/// The log says that it happened and where, once for many times, and never
/// what was typed.
#[tokio::test]
async fn the_log_says_from_where_somebody_could_not_sign_in() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    hub.add("light", "Leselampe", Some(("on", json!({}))))?;
    let mut browser = hub.signed_in("en").await?;
    browser.get("/").await?;
    assert_eq!(hub.lines.all(), [""; 0]);

    browser.from = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 9));
    for number in 0..4 {
        let password = format!("sommer-{number}");
        let answer = browser.try_to_sign_in("Großmutter", &password).await?;
        assert_eq!(message(&answer), Some("wrong"));
    }
    let lines = hub.lines.all();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("127.0.0.9"), "{lines:?}");
    assert!(lines[0].contains("could not sign in"), "{lines:?}");
    let cookie = browser.cookies.get(COOKIE).ok_or("no such cookie")?;
    for word in ["Großmutter", "sommer", &hub.password, cookie, "Leselampe"] {
        assert!(!lines[0].contains(word), "{lines:?}");
    }
    hub.stop().await
}
