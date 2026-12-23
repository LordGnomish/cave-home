// SPDX-License-Identifier: Apache-2.0
//! Who may read and write, and how somebody says who they are.

use crate::support::{HOUSEHOLD, Hub, Scratch, TestResult, good, json, refused, wide};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use cave_home_notify::{Limits, SECRETS_FILE, SETTINGS_FILE, Settings, SettingsError};
use reqwest::RequestBuilder;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn nothing_is_open_by_itself() -> TestResult {
    let hub = Hub::new().await?;
    let http = &hub.http;
    // One that is there cannot be told from one that is not.
    for topic in ["anna", "doorbell", "nothing"] {
        for path in ["json?poll=1", "sse?poll=1", "raw?poll=1", "auth", "publish"] {
            let request = http.get(hub.url(&format!("/{topic}/{path}")));
            assert_eq!(refused(request).await?, (403, 40301), "{topic}/{path}");
        }
        let request = http.post(hub.url(&format!("/{topic}"))).body("a");
        assert_eq!(refused(request).await?, (403, 40301), "{topic}");
        let request = http.delete(hub.url(&format!("/{topic}/a")));
        assert_eq!(refused(request).await?, (403, 40301), "{topic}");
    }
    let request = http.post(hub.url("/")).body("{\"topic\":\"anna\"}");
    assert_eq!(refused(request).await?, (403, 40301));
    Ok(())
}

#[tokio::test]
async fn everybody_has_their_own() -> TestResult {
    let hub = Hub::new().await?;
    let forbidden = (403, 40301);
    assert_eq!(
        refused(hub.get("ben", "/anna/json?poll=1")?).await?,
        forbidden
    );
    assert_eq!(
        refused(hub.post("ben", "/anna")?.body("a")).await?,
        forbidden
    );
    // Reading is not writing, and one of two is not both.
    good(hub.get("anna", "/doorbell/json?poll=1")?).await?;
    assert_eq!(
        refused(hub.post("anna", "/doorbell")?.body("a")).await?,
        forbidden
    );
    assert_eq!(
        refused(hub.get("gate", "/doorbell/json?poll=1")?).await?,
        forbidden
    );
    assert_eq!(
        refused(hub.get("ben", "/ben,anna/json?poll=1")?).await?,
        forbidden
    );
    // Without a name, where everybody may.
    good(hub.http.post(hub.url("/weather")).body("sunny")).await?;
    good(hub.http.get(hub.url("/weather/json?poll=1"))).await?;
    Ok(())
}

#[tokio::test]
async fn a_name_and_a_password_or_a_token() -> TestResult {
    let hub = Hub::new().await?;
    let (password, token) = (hub.sign_in("anna", "password")?, hub.token("anna")?);
    let auth = || hub.http.get(hub.url("/anna/auth"));
    let basic = format!("Basic {}", STANDARD.encode(format!("anna:{password}")));
    let given: Vec<RequestBuilder> = vec![
        auth().basic_auth("anna", Some(&password)),
        auth().bearer_auth(&token),
        // As curl does it with a token alone.
        auth().basic_auth("", Some(&token)),
        // For a page that cannot send headers.
        auth().query(&[("auth", URL_SAFE_NO_PAD.encode(&basic))]),
        auth().query(&[("auth", URL_SAFE_NO_PAD.encode(format!("Bearer {token}")))]),
    ];
    for request in given {
        assert_eq!(json(request).await?["success"], true);
    }
    let wrong: Vec<RequestBuilder> = vec![
        auth().basic_auth("anna", Some("wrong")),
        auth().basic_auth("ben", Some(&password)),
        auth().basic_auth("nobody", Some(&password)),
        auth().bearer_auth("tk_wrong"),
        auth().header("Authorization", "Basic ???"),
        auth().query(&[("auth", "???")]),
        // Also where nobody has to sign in.
        hub.http
            .get(hub.url("/weather/auth"))
            .bearer_auth("tk_wrong"),
    ];
    for request in wrong {
        assert_eq!(refused(request).await?, (401, 40101));
    }
    Ok(())
}

/// Whoever tries many passwords has to wait, and nobody else does.
#[tokio::test]
async fn wrong_passwords_have_a_pace() -> TestResult {
    let limits = Limits {
        wrong_sign_ins: 3,
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let auth = || hub.http.get(hub.url("/anna/auth"));
    for _ in 0..3 {
        let request = auth().bearer_auth("tk_wrong");
        assert_eq!(refused(request).await?, (401, 40101));
    }
    let request = auth().bearer_auth("tk_wrong");
    assert_eq!(refused(request).await?, (429, 42909));
    // The right one does not help either: the answer would say that it is.
    let request = auth().bearer_auth(hub.token("anna")?);
    assert_eq!(refused(request).await?, (429, 42909));
    // Who does not sign in is not held up.
    good(hub.http.get(hub.url("/weather/auth"))).await?;
    Ok(())
}

/// The passwords for other servers are nobody else's business.
#[test]
fn a_file_with_passwords_is_private() -> TestResult {
    let scratch = Scratch::new()?;
    let settings = "address: http://hub.example.org\npeople: [{name: Anna}]\nother_ways:\n  - \
                    {name: board, type: webhook, address: 'https://example.net/hush'}\n";
    scratch.write(SETTINGS_FILE, settings)?;
    scratch.write(SECRETS_FILE, "board: hush\n")?;
    let settings = Settings::read(scratch.path())?.ok_or("no settings")?;
    let shown = format!("{settings:?}");
    assert!(shown.contains("board"), "{shown}");
    assert!(!shown.contains("hush"), "{shown}");
    let path = scratch.path().join(SECRETS_FILE);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
    let refused = Settings::read(scratch.path()).err().ok_or("it was read")?;
    assert!(matches!(refused, SettingsError::OpenToOthers { .. }));
    assert!(refused.to_string().contains("chmod 600"), "{refused}");
    // Without settings there are no messages, and that is no mistake.
    std::fs::remove_file(scratch.path().join(SETTINGS_FILE))?;
    assert!(Settings::read(scratch.path())?.is_none());
    Ok(())
}

/// A phone was lost: whoever has it hears nothing more.
#[tokio::test]
async fn a_new_sign_in_ends_what_is_open() -> TestResult {
    let hub = Hub::new().await?;
    let mut lost = hub.stream("anna", "/anna/json").await?;
    let mut other = hub.stream("ben", "/ben/json").await?;
    assert_eq!(lost.next().await?["event"], "open");
    let before = hub.token("anna")?;
    let new = hub.notifications.renew_sign_in("anna").await?;
    assert_eq!(new.name, "anna");
    let request = hub.http.post(hub.url("/anna")).bearer_auth(&new.token);
    json(request.body("not for the lost phone")).await?;
    assert_eq!(lost.line().await?, None);
    hub.say("ben", "ben", "still there").await?;
    assert_eq!(other.message().await?["message"], "still there");
    let request = hub.http.get(hub.url("/anna/auth")).bearer_auth(before);
    assert_eq!(refused(request).await?, (401, 40101));
    Ok(())
}
