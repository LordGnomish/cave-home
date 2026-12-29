// SPDX-License-Identifier: Apache-2.0
//! A picture of a camera of the home with a message.

use crate::others::{Web, log};
use crate::support::{Hub, Scratch, TestError, TestResult, at_most, refused, send, wide, within};
use cave_home_notify::{Limits, MESSAGES_FILE};
use futures_util::future::{join, join_all};
use parking_lot::Mutex;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use time::OffsetDateTime;

const DOOR: &str = "/api/camera_proxy/camera.front_door";

/// The first bytes of a JPEG, and `more` behind them.
fn jpeg(more: &[u8]) -> Vec<u8> {
    [&[0xff, 0xd8, 0xff, 0xe0], more].concat()
}

/// Have the cameras of `hub` give what `picture` has for them.
fn cameras(hub: &Hub, picture: impl Fn(&str) -> Result<Vec<u8>, String> + Send + Sync + 'static) {
    let take = move |camera: String| {
        let taken = picture(&camera);
        Box::pin(async move { taken }) as _
    };
    hub.notifications.pictures_from(Box::new(take));
}

async fn tell(hub: &Hub, service: &str, data: Value) -> TestResult {
    let data = json!({ "message": "Somebody is at the door", "data": data });
    let services = hub.home.services();
    let call = services.call("notify", service, Some(data), None, false);
    within(call).await??;
    Ok(())
}

/// The last message of `name`.
async fn last(hub: &Hub, name: &str) -> Result<Value, TestError> {
    let mut all = hub.poll(name, &format!("/{name}/json?poll=1")).await?;
    Ok(all.pop().ok_or("no message")?)
}

fn address(message: &Value) -> Result<&str, TestError> {
    let address = message["attachment"]["url"].as_str();
    Ok(address.ok_or_else(|| format!("no picture: {message}"))?)
}

/// The app fetches it without a sign-in, as from any other server.
#[tokio::test]
async fn a_picture_comes_with_the_message() -> TestResult {
    let hub = Hub::new().await?;
    let asked = Arc::new(Mutex::new(Vec::new()));
    let hears = asked.clone();
    cameras(&hub, move |camera| {
        hears.lock().push(camera.to_owned());
        Ok(jpeg(b"the door"))
    });
    tell(&hub, "anna", json!({ "image": DOOR })).await?;
    let message = last(&hub, "anna").await?;
    let picture = &message["attachment"];
    assert_eq!(picture["name"], "front_door.jpg");
    assert_eq!(picture["type"], "image/jpeg");
    assert_eq!(picture["size"], 12);
    let left = picture["expires"].as_i64().ok_or("it has no end")?;
    let left = left - OffsetDateTime::now_utc().unix_timestamp();
    assert!((3 * 3600 - 120..=3 * 3600).contains(&left), "{left}");
    let address = address(&message)?;
    assert!(address.starts_with(&hub.url("/file/")), "{address}");
    let answer = send(hub.http.get(address)).await?;
    assert_eq!(answer.status(), StatusCode::OK);
    assert_eq!(answer.headers()["content-type"], "image/jpeg");
    assert_eq!(answer.headers()["cache-control"], "no-store");
    assert_eq!(answer.headers()["x-content-type-options"], "nosniff");
    assert_eq!(within(answer.bytes()).await??, jpeg(b"the door"));
    let head = send(hub.http.head(address)).await?;
    assert_eq!(head.headers()["content-length"], "12");
    assert_eq!(*asked.lock(), ["camera.front_door"]);
    Ok(())
}

/// The camera an iPhone would show live. One picture of it is what this app has.
#[tokio::test]
async fn the_camera_can_stand_in_entity_id() -> TestResult {
    let hub = Hub::new().await?;
    cameras(&hub, |camera| Ok(jpeg(camera.as_bytes())));
    tell(&hub, "anna", json!({ "entity_id": "camera.garden" })).await?;
    let message = last(&hub, "anna").await?;
    assert_eq!(message["attachment"]["name"], "garden.jpg");
    // What is said about the picture itself goes first.
    let both = json!({ "entity_id": "camera.garden", "image": "https://example.org/a.png" });
    tell(&hub, "anna", both).await?;
    let message = last(&hub, "anna").await?;
    assert_eq!(address(&message)?, "https://example.org/a.png");
    assert!(message["attachment"]["expires"].is_null());
    Ok(())
}

/// The camera is asked once, and all see the same.
#[tokio::test]
async fn the_family_sees_one_picture() -> TestResult {
    let hub = Hub::new().await?;
    let count = Arc::new(AtomicUsize::new(0));
    let counts = count.clone();
    cameras(&hub, move |_| {
        counts.fetch_add(1, Ordering::Relaxed);
        Ok(jpeg(b""))
    });
    tell(&hub, "family", json!({ "image": DOOR })).await?;
    let (anna, ben) = (last(&hub, "anna").await?, last(&hub, "ben").await?);
    assert_eq!(address(&anna)?, address(&ben)?);
    assert_eq!(count.load(Ordering::Relaxed), 1);
    Ok(())
}

#[tokio::test]
async fn the_address_ends() -> TestResult {
    let limits = Limits {
        picture_kept: Duration::from_secs(1),
        ..wide()
    };
    let hub = Hub::with(crate::support::HOUSEHOLD, limits).await?;
    cameras(&hub, |_| Ok(jpeg(b"")));
    tell(&hub, "anna", json!({ "image": DOOR })).await?;
    let message = last(&hub, "anna").await?;
    let address = address(&message)?;
    within(async {
        while send(hub.http.get(address)).await?.status() == StatusCode::OK {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, TestError>(())
    })
    .await??;
    assert_eq!(refused(hub.http.get(address)).await?, (404, 40401));
    let other = hub.url("/file/abcdefghijklmnopqrstuvwxyz012345.jpg");
    assert_eq!(refused(hub.http.get(other)).await?, (404, 40401));
    Ok(())
}

/// A phone that asks for old pictures is not one with a wrong password.
#[tokio::test]
async fn who_looks_for_an_old_picture_can_still_sign_in() -> TestResult {
    let limits = Limits {
        wrong_sign_ins: 2,
        ..wide()
    };
    let hub = Hub::with(crate::support::HOUSEHOLD, limits).await?;
    for _ in 0..5 {
        let old = hub.url("/file/abcdefghijklmnopqrstuvwxyz012345.jpg");
        assert_eq!(refused(hub.http.get(old)).await?, (404, 40401));
    }
    hub.poll("anna", "/anna/json?poll=1").await?;
    Ok(())
}

/// Nobody has to sign in for a picture, and so nobody can ask without an end.
#[tokio::test]
async fn whoever_asks_for_pictures_has_a_pace() -> TestResult {
    let limits = Limits {
        requests: 3,
        ..Limits::default()
    };
    let hub = Hub::with(crate::support::HOUSEHOLD, limits).await?;
    let old = hub.url("/file/abcdefghijklmnopqrstuvwxyz012345.jpg");
    let mut statuses = Vec::new();
    for _ in 0..4 {
        statuses.push(send(hub.http.get(&old)).await?.status().as_u16());
    }
    assert_eq!(statuses, [404, 404, 404, 429]);
    Ok(())
}

#[tokio::test]
async fn old_pictures_make_room_for_new_ones() -> TestResult {
    let limits = Limits {
        picture_bytes: 400,
        ..wide()
    };
    let hub = Hub::with(crate::support::HOUSEHOLD, limits).await?;
    cameras(&hub, |_| Ok(jpeg(&[0; 96])));
    let mut addresses = Vec::new();
    for tag in 0..5 {
        tell(&hub, "anna", json!({ "image": DOOR, "tag": tag })).await?;
        addresses.push(address(&last(&hub, "anna").await?)?.to_owned());
    }
    let mut statuses = Vec::new();
    for address in &addresses {
        statuses.push(send(hub.http.get(address)).await?.status().as_u16());
    }
    assert_eq!(statuses, [404, 200, 200, 200, 200]);
    Ok(())
}

/// The words are what matters: they come without the picture, and the log says why.
#[tokio::test]
async fn a_message_comes_without_a_picture_that_is_not_there() -> TestResult {
    log();
    let hub = Hub::new().await?;
    tell(&hub, "anna", json!({ "image": DOOR })).await?;
    let message = last(&hub, "anna").await?;
    assert_eq!(message["message"], "Somebody is at the door");
    assert!(message["attachment"].is_null());
    log().line("`anna`", "no camera of your home").await?;
    cameras(&hub, |camera| match camera {
        "camera.away" => Err("the camera gives no picture at the moment".to_owned()),
        "camera.page" => Ok(b"<html>".to_vec()),
        _ => Ok(jpeg(&vec![0; 9 * 1024 * 1024])),
    });
    for (camera, why) in [
        ("camera.away", "the camera gives no picture at the moment"),
        ("camera.page", "is no picture"),
        ("camera.large", "too large"),
    ] {
        let data = json!({ "image": format!("/api/camera_proxy/{camera}"), "tag": camera });
        tell(&hub, "anna", data).await?;
        assert!(last(&hub, "anna").await?["attachment"].is_null());
        log().line("`anna`", why).await?;
    }
    // These are no cameras, whatever would give a picture for them.
    cameras(&hub, |_| Ok(jpeg(b"")));
    for wrong in [
        "/local/a.jpg",
        "/api/camera_proxy/light.hall",
        "/api/camera_proxy/",
    ] {
        tell(&hub, "anna", json!({ "image": wrong, "tag": wrong })).await?;
        assert!(last(&hub, "anna").await?["attachment"].is_null(), "{wrong}");
    }
    Ok(())
}

#[tokio::test]
async fn a_message_does_not_wait_long_for_its_picture() -> TestResult {
    log();
    let limits = Limits {
        picture_patience: Duration::from_millis(50),
        ..wide()
    };
    let hub = Hub::with(crate::support::HOUSEHOLD, limits).await?;
    let never = |_| Box::pin(std::future::pending()) as _;
    hub.notifications.pictures_from(Box::new(never));
    let told = tell(&hub, "ben", json!({ "image": DOOR }));
    at_most(Duration::from_secs(5), told).await??;
    assert!(last(&hub, "ben").await?["attachment"].is_null());
    log().line("`ben`", "takes too long").await?;
    Ok(())
}

/// The door was open for a moment. The phone shows only the last message with a tag, so
/// that has to be the one that was said last, and not the one with the slow picture.
#[tokio::test]
async fn what_is_said_later_with_a_tag_comes_later() -> TestResult {
    let limits = Limits {
        picture_patience: Duration::from_millis(300),
        ..wide()
    };
    let hub = Hub::with(crate::support::HOUSEHOLD, limits).await?;
    let never = |_| Box::pin(std::future::pending()) as _;
    hub.notifications.pictures_from(Box::new(never));
    let services = hub.home.services();
    let say = |text: String, data: Value| {
        let data = Some(json!({ "message": text, "data": data }));
        services.call("notify", "family", data, None, false)
    };
    let open = (0..10).map(|number| {
        let data = json!({ "tag": "door", "image": DOOR });
        say(format!("The door is open {number}"), data)
    });
    let closed = say("The door is closed".to_owned(), json!({ "tag": "door" }));
    let told = join(join_all(open), closed);
    // All cameras are asked at once, so ten pictures take no longer than one.
    let (open, closed) = at_most(Duration::from_secs(2), told).await?;
    closed?;
    open.into_iter().collect::<Result<Vec<_>, _>>()?;
    for name in ["anna", "ben"] {
        assert_eq!(last(&hub, name).await?["message"], "The door is closed");
    }
    Ok(())
}

/// Nothing of a camera is on the disk or goes to another server, and after a
/// restart no message says that there is a picture.
#[tokio::test]
async fn the_picture_stays_in_the_home() -> TestResult {
    let mut web = Web::new(&[]).await?;
    let settings = format!(
        "people:\n  - name: Anna\n    also: board\nother_ways:\n  - name: board\n    type: \
         webhook\n    address: http://{}/\n",
        web.address
    );
    let hub = Hub::start(Scratch::new()?, &settings, wide()).await?;
    cameras(&hub, |_| Ok(jpeg(b"the front door of the house")));
    tell(&hub, "anna", json!({ "image": DOOR })).await?;
    let sent: Value = serde_json::from_str(&web.next().await?.body)?;
    assert_eq!(sent["message"], "Somebody is at the door");
    assert!(sent["attachment"].is_null(), "{sent}");
    tell(
        &hub,
        "anna",
        json!({ "image": "https://example.org/a.png" }),
    )
    .await?;
    let sent: Value = serde_json::from_str(&web.next().await?.body)?;
    assert_eq!(address(&sent)?, "https://example.org/a.png");
    let scratch = hub.stop().await?;
    let whole = b"the front door of the house";
    for file in std::fs::read_dir(scratch.path())? {
        let path = file?.path();
        if path.is_file() {
            let content = std::fs::read(&path)?;
            let has = content.windows(whole.len()).any(|part| part == whole);
            assert!(!has, "{}", path.display());
        }
    }
    let hub = Hub::start(scratch, &settings, wide()).await?;
    let all = hub.poll("anna", "/anna/json?poll=1").await?;
    assert_eq!(all.len(), 2);
    assert!(all[0]["attachment"].is_null());
    assert_eq!(address(&all[1])?, "https://example.org/a.png");
    assert!(!hub.scratch.read(MESSAGES_FILE)?.contains("/file/"));
    Ok(())
}
