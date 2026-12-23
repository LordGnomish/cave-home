// SPDX-License-Identifier: Apache-2.0
//! Who is signed in after the hub was started again.

use crate::client::Browser;
use crate::support::{Hub, Scratch, TestError, TestResult, settings, within};
use cave_home_portal_server::PreparedPortal;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::time::Duration;
use tokio::time::sleep;

const SESSIONS: &str = "portal-sessions.json";
const SIGN_IN: &str = "portal-sign-in.txt";

/// Whether `browser` sees the home on `hub`, which has another port than the
/// one before.
async fn is_in(hub: &Hub, browser: &Browser) -> Result<bool, TestError> {
    let mut there = hub.browser("en");
    there.cookies.clone_from(&browser.cookies);
    let answer = there.get("/").await?;
    match (answer.status, answer.leads_to()) {
        (200, _) => Ok(true),
        (303, Some("/sign-in")) => Ok(false),
        _ => Err(format!("{answer:?}").into()),
    }
}

#[tokio::test]
async fn a_restart_signs_nobody_out() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browsers = Vec::new();
    for _ in 0..3 {
        browsers.push(hub.signed_in("en").await?);
    }
    hub.stop().await?;
    for _ in 0..2 {
        let hub = Hub::start(folder.path()).await?;
        for browser in &browsers {
            assert!(is_in(&hub, browser).await?);
        }
        hub.stop().await?;
    }
    Ok(())
}

/// A button on a page that was open while the hub started again still works.
#[tokio::test]
async fn the_token_of_a_page_is_the_same_after_a_restart() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.signed_in("en").await?;
    hub.add("switch", "Fan", Some(("on", serde_json::json!({}))))?;
    let token = browser.get("/").await?.token()?;
    hub.stop().await?;
    let hub = Hub::start(folder.path()).await?;
    hub.add("switch", "Fan", Some(("on", serde_json::json!({}))))?;
    let mut again = hub.browser("en");
    again.cookies = browser.cookies;
    assert_eq!(again.get("/").await?.token()?, token);
    hub.stop().await
}

/// A browser keeps a cookie for 400 days, so it gets it anew now and then: on
/// the first page after a start, and once a day after that.
#[tokio::test]
async fn a_browser_is_given_its_cookie_again() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let browser = hub.signed_in("en").await?;
    let mut there = browser.clone();
    let page = there.get("/").await?;
    assert_eq!(page.header("set-cookie"), None, "it has just got it");
    hub.stop().await?;

    let hub = Hub::start(folder.path()).await?;
    let mut there = hub.browser("en");
    there.cookies.clone_from(&browser.cookies);
    let page = there.get("/").await?;
    let cookie = page.header("set-cookie").ok_or("no cookie")?;
    assert!(cookie.ends_with("; Max-Age=34560000"), "{cookie}");
    assert_eq!(there.cookies, browser.cookies, "it is another one");
    assert_eq!(there.get("/").await?.header("set-cookie"), None);
    hub.stop().await
}

/// Whoever has the file is not in with it.
#[tokio::test]
async fn the_file_has_nothing_that_opens_the_home() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let mut browser = hub.signed_in("en").await?;
    hub.add("switch", "Fan", Some(("on", serde_json::json!({}))))?;
    let token = browser.get("/").await?.token()?;
    let password = hub.password.clone();
    hub.stop().await?;

    let path = folder.path().join(SESSIONS);
    let mode = fs::metadata(&path)?.permissions().mode() & 0o7777;
    assert_eq!(mode, 0o600);
    let text = fs::read_to_string(&path)?;
    let cookie = browser.cookies.values().next().ok_or("no cookie")?;
    for secret in [cookie, &token, &password, &password.replace('-', "")] {
        assert!(!text.contains(secret.as_str()), "{text}");
    }

    // What is in there is no cookie either.
    let hub = Hub::start(folder.path()).await?;
    let digits = |character: char| !character.is_ascii_hexdigit();
    let mut tried = 0;
    for value in text.split(digits).filter(|value| value.len() == 64) {
        let mut browser = hub.browser("en");
        let name = "cave-home-session".to_owned();
        browser.cookies.insert(name, value.to_owned());
        assert!(!is_in(&hub, &browser).await?);
        tried += 1;
    }
    assert_eq!(tried, 1, "{text}");
    hub.stop().await
}

#[tokio::test]
async fn a_new_password_signs_everybody_out() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let browser = hub.signed_in("en").await?;
    let before = hub.password.clone();
    hub.stop().await?;

    // Somebody has deleted the file, and the hub has made a new sign-in.
    fs::remove_file(folder.path().join(SIGN_IN))?;
    let hub = Hub::start(folder.path()).await?;
    assert_ne!(hub.password, before);
    let path = folder.path().join(SESSIONS);
    within(async {
        while fs::read_to_string(&path).is_ok_and(|list| !list.contains("\"sessions\": {}")) {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    assert!(!is_in(&hub, &browser).await?);
    let browser = hub.signed_in("en").await?;
    hub.stop().await?;

    // Somebody has put another one into the file that is there.
    let path = folder.path().join(SIGN_IN);
    fs::write(&path, format!("name: family\npassword: {before}\n"))?;
    let hub = Hub::start(folder.path()).await?;
    assert!(!is_in(&hub, &browser).await?);
    hub.stop().await
}

/// It is a list of who need not sign in again, and a home starts without it.
#[tokio::test]
async fn a_damaged_file_costs_everybody_one_sign_in_and_nothing_else() -> TestResult {
    let newer = "{ \"version\": 2, \"sessions\": {} }";
    let not_hex = "{ \"version\": 1, \"sessions\": { \"abc\": 1 } }";
    // Nobody reads so far.
    let too_much = " ".repeat(1024 * 1024) + "{ \"version\": 1, \"sessions\": {} }";
    for content in ["", "{", "[]", newer, not_hex, &too_much, "\u{feff}{}"] {
        let folder = Scratch::new()?;
        let hub = Hub::start(folder.path()).await?;
        let browser = hub.signed_in("en").await?;
        hub.stop().await?;
        let path = folder.path().join(SESSIONS);
        fs::write(&path, content)?;

        let hub = Hub::start(folder.path()).await?;
        let lines = hub.lines.all();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(SESSIONS), "{lines:?}");
        assert!(lines[0].contains("sign in once more"), "{lines:?}");
        assert!(!is_in(&hub, &browser).await?);
        let browser = hub.signed_in("en").await?;
        hub.stop().await?;

        let hub = Hub::start(folder.path()).await?;
        assert_eq!(hub.lines.all(), [""; 0]);
        assert!(is_in(&hub, &browser).await?);
        hub.stop().await?;
    }
    Ok(())
}

#[test]
fn a_file_that_cannot_be_read_is_known_before_anything_runs() -> TestResult {
    let folder = Scratch::new()?;
    // A name that leads to itself cannot be read, not even by the
    // administrator, as whom tests may run.
    let path = folder.path().join(SESSIONS);
    symlink(&path, &path)?;
    let prepared = PreparedPortal::prepare(settings(folder.path()).0);
    let error = prepared.err().ok_or("it is ready to start")?.to_string();
    assert!(error.contains(SESSIONS), "{error}");
    assert!(error.contains("cannot be read"), "{error}");
    let lower = error.replace(SESSIONS, "").to_ascii_lowercase();
    for word in ["session", "cookie", "json", "server"] {
        assert!(!lower.contains(word), "`{word}` in: {error}");
    }
    Ok(())
}

/// The list is on the disk soon after somebody has signed in, not only when
/// the hub stops in order.
#[tokio::test]
async fn a_hub_that_loses_its_power_signs_nobody_out() -> TestResult {
    let folder = Scratch::new()?;
    let hub = Hub::start(folder.path()).await?;
    let browser = hub.signed_in("en").await?;
    let path = folder.path().join(SESSIONS);
    within(async {
        while !path.exists() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    // What the disk has at this moment is all there is after the power is
    // back.
    let after = Scratch::new()?;
    for name in [SESSIONS, SIGN_IN] {
        fs::copy(folder.path().join(name), after.path().join(name))?;
    }
    hub.stop().await?;
    let hub = Hub::start(after.path()).await?;
    assert!(is_in(&hub, &browser).await?);
    hub.stop().await
}
