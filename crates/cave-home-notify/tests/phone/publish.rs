// SPDX-License-Identifier: Apache-2.0
//! Writing a message, in each of the ways ntfy documents.

use crate::support::{HOUSEHOLD, Hub, Scratch, TestResult, good, json, refused, send, texts, wide};
use cave_home_notify::Lang;
use reqwest::{Method, StatusCode};
use serde_json::json;

#[tokio::test]
async fn a_text_with_headers() -> TestResult {
    let hub = Hub::new().await?;
    let request = hub
        .post("anna", "/anna")?
        .header("Title", "Cellar")
        .header("X-Priority", "urgent")
        .header("Tags", "droplet, cellar")
        .header("Click", "https://example.org/cellar")
        .header("Icon", "https://example.org/icon.png")
        .header("Attach", "https://example.org/photos/cellar.jpg")
        .header("Markdown", "yes")
        .header("Actions", "view, Look, https://example.org, clear=true")
        .body("It is **wet**.\n");
    let sent = json(request).await?;
    assert_eq!(sent["event"], "message");
    assert_eq!(sent["topic"], "anna");
    assert_eq!(sent["message"], "It is **wet**.");
    assert_eq!(sent["title"], "Cellar");
    assert_eq!(sent["priority"], 5);
    assert_eq!(sent["tags"], json!(["droplet", "cellar"]));
    assert_eq!(sent["click"], "https://example.org/cellar");
    assert_eq!(sent["icon"], "https://example.org/icon.png");
    assert_eq!(sent["attachment"]["name"], "cellar.jpg");
    assert_eq!(sent["content_type"], "text/markdown");
    assert_eq!(sent["actions"][0]["label"], "Look");
    assert_eq!(sent["actions"][0]["clear"], true);
    assert_eq!(sent["id"].as_str().map(str::len), Some(12));
    // Kept for twelve hours, and the same for everybody who reads it.
    let time = sent["time"].as_u64().ok_or("no time")?;
    assert_eq!(sent["expires"], time + 12 * 60 * 60);
    assert_eq!(hub.poll("anna", "/anna/json?poll=1").await?, [sent]);
    Ok(())
}

#[tokio::test]
async fn letters_of_every_alphabet_in_a_header() -> TestResult {
    let hub = Hub::new().await?;
    for title in [
        "Çamaşır 🧺",
        "=?UTF-8?B?w4dhbWHFn8SxciDwn6e6?=",
        "=?utf-8?q?=C3=87ama=C5=9F=C4=B1r_=F0=9F=A7=BA?=",
    ] {
        let request = hub.post("anna", "/anna")?.header("Title", title.as_bytes());
        assert_eq!(json(request).await?["title"], "Çamaşır 🧺", "{title}");
    }
    Ok(())
}

#[tokio::test]
async fn one_message_as_json() -> TestResult {
    let hub = Hub::new().await?;
    let body = json!({
        "topic": "anna",
        "title": "Garage",
        "message": "Still open",
        "priority": 4,
        "tags": ["car"],
        "click": "https://example.org",
        "actions": [{ "action": "http", "label": "Close", "url": "https://example.org/close",
                      "headers": { "X-A": "b" } }],
        "sequence_id": "garage",
    });
    let sent = json(hub.post("anna", "/")?.body(body.to_string())).await?;
    assert_eq!(sent["title"], "Garage");
    assert_eq!(sent["message"], "Still open");
    assert_eq!(sent["priority"], 4);
    assert_eq!(sent["tags"], json!(["car"]));
    assert_eq!(sent["sequence_id"], "garage");
    assert_eq!(sent["actions"][0]["headers"]["X-A"], "b");
    // Some programs write down what they do not have.
    let nothing = json!({
        "topic": "anna", "message": null, "title": null, "priority": null, "tags": null,
        "click": null, "actions": null, "markdown": null, "delay": null, "attach": null,
    });
    let sent = json(hub.post("anna", "/")?.body(nothing.to_string())).await?;
    assert_eq!(sent["message"], "triggered");
    assert!(sent["tags"].is_null() && sent["actions"].is_null());
    let button = json!({ "action": "view", "label": "a", "url": "https://example.org",
                         "clear": null, "headers": null, "body": null });
    let body = json!({ "topic": "anna", "actions": [button] });
    let sent = json(hub.post("anna", "/")?.body(body.to_string())).await?;
    assert_eq!(sent["actions"][0]["clear"], false);
    for (body, code) in [
        ("{", 40024),
        ("[]", 40024),
        ("{\"message\":\"a\"}", 40009),
        ("{\"topic\":\"a b\"}", 40009),
        ("{\"topic\":\"anna\",\"priority\":9}", 40007),
        (
            "{\"topic\":\"anna\",\"actions\":[{\"action\":\"view\"}]}",
            40018,
        ),
    ] {
        let answer = refused(hub.post("anna", "/")?.body(body)).await?;
        assert_eq!(answer, (400, code), "{body}");
    }
    Ok(())
}

/// For a device that can only open an address.
#[tokio::test]
async fn an_address_that_is_opened() -> TestResult {
    let hub = Hub::new().await?;
    let sent = json(hub.get("gate", "/doorbell/trigger")?).await?;
    assert_eq!(sent["message"], "triggered");
    for word in ["publish", "send"] {
        let path = format!("/doorbell/{word}?message=Somebody+is%20there&p=high&ta=bell&t=Gate");
        let sent = json(hub.get("gate", &path)?).await?;
        assert_eq!(sent["message"], "Somebody is there");
        assert_eq!(sent["title"], "Gate");
        assert_eq!(sent["priority"], 4);
        assert_eq!(sent["tags"], json!(["bell"]));
    }
    Ok(())
}

#[tokio::test]
async fn a_message_takes_the_place_of_another_and_goes() -> TestResult {
    let hub = Hub::new().await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    let first = hub.say("anna", "anna", "Washing, 40 minutes").await?;
    assert!(first["sequence_id"].is_null());
    let id = first["id"].as_str().ok_or("no id")?;
    let second = hub
        .say("anna", &format!("anna/{id}"), "Washing, 20 minutes")
        .await?;
    assert_eq!(second["sequence_id"], id);
    let request = hub.post("anna", "/anna")?.header("X-Sequence-ID", id);
    assert_eq!(json(request).await?["sequence_id"], id);

    let read = json(
        hub.http
            .put(hub.url(&format!("/anna/{id}/clear")))
            .bearer_auth(hub.token("anna")?),
    )
    .await?;
    assert_eq!(read["event"], "message_clear");
    assert_eq!(read["sequence_id"], id);
    let gone = hub
        .http
        .request(Method::DELETE, hub.url(&format!("/anna/{id}")));
    let gone = json(gone.bearer_auth(hub.token("anna")?)).await?;
    assert_eq!(gone["event"], "message_delete");
    for (path, event) in [
        ("read", "message_clear"),
        ("clear", "message_clear"),
        ("delete", "message_delete"),
    ] {
        let said = json(hub.get("anna", &format!("/anna/{id}/{path}"))?).await?;
        assert_eq!(said["event"], event);
    }
    let mut events = Vec::new();
    for _ in 0..8 {
        let heard = phone.message().await?;
        assert!(heard["id"] == id || heard["sequence_id"] == id);
        events.push(heard["event"].as_str().unwrap_or_default().to_owned());
    }
    assert_eq!(events[..3], ["message"; 3]);
    assert_eq!(events[3..5], ["message_clear", "message_delete"]);
    // Somebody who was away hears of all of it.
    assert_eq!(hub.poll("anna", "/anna/json?poll=1").await?.len(), 8);
    Ok(())
}

#[tokio::test]
async fn a_message_that_is_not_kept() -> TestResult {
    let hub = Hub::new().await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    let sent = json(
        hub.post("anna", "/anna")?
            .header("Cache", "no")
            .body("psst"),
    )
    .await?;
    assert!(sent["expires"].is_null());
    assert_eq!(phone.message().await?["message"], "psst");
    assert_eq!(hub.poll("anna", "/anna/json?poll=1").await?.len(), 0);
    Ok(())
}

#[tokio::test]
async fn what_cannot_be_a_message() -> TestResult {
    let hub = Hub::new().await?;
    let long = "x".repeat(1025);
    for (name, value, code) in [
        ("Priority", "loud", 40007),
        ("Actions", "fly, Away", 40018),
        ("Title", long.as_str(), 40057),
        ("Tags", long.as_str(), 40058),
        ("Attach", "cellar.jpg", 40013),
        ("Icon", "icon", 40021),
        ("Filename", "a.txt", 40014),
        ("X-Sequence-ID", "a b", 40049),
        ("Email", "anna@example.org", 40001),
        ("Call", "yes", 40032),
        ("Template", "yes", 40000),
        ("Delay", "some day", 40004),
        ("Delay", "5s", 40005),
        ("Delay", "4 days", 40006),
    ] {
        let request = hub.post("anna", "/anna")?.header(name, value).body("a");
        assert_eq!(refused(request).await?, (400, code), "{name}: {value}");
    }
    let request = hub.post("anna", "/anna")?.body(vec![0xff, 0xfe]);
    assert_eq!(refused(request).await?, (400, 40011));
    assert_eq!(hub.poll("anna", "/anna/json?poll=1").await?.len(), 0);
    // The header of RFC 9218 with the same name is about the request.
    let request = hub
        .post("anna", "/anna")?
        .header("Priority", "u=1, i")
        .header("p", "low");
    assert_eq!(json(request.body("a")).await?["priority"], 2);
    Ok(())
}

#[tokio::test]
async fn health_and_information() -> TestResult {
    let hub = Hub::new().await?;
    let health = json(hub.http.get(hub.url("/v1/health"))).await?;
    assert_eq!(health["healthy"], true);
    let config = json(hub.http.get(hub.url("/v1/config"))).await?;
    assert_eq!(config["base_url"], hub.url(""));
    assert_eq!(config["enable_login"], true);
    assert_eq!(config["enable_signup"], false);
    assert!(config["disallowed_topics"].is_array());
    // Who lives here is nobody's business.
    assert!(!config.to_string().contains("anna"));
    let options = hub.http.request(Method::OPTIONS, hub.url("/anna"));
    let answer = good(options).await?;
    assert_eq!(answer.headers()["access-control-allow-origin"], "*");
    for path in ["/", "/v1/none", "/anna", "/a/b/c/d", "/anna/nothing/at"] {
        let request = hub.http.get(hub.url(path));
        assert_eq!(
            send(request).await?.status(),
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    Ok(())
}

/// What one phone writes, another one shows.
#[tokio::test]
async fn a_topic_for_several() -> TestResult {
    let hub = Hub::new().await?;
    let mut anna = hub.stream("anna", "/doorbell/json").await?;
    let mut ben = hub.stream("ben", "/ben,doorbell/json").await?;
    hub.say("gate", "doorbell", "Somebody rang").await?;
    assert_eq!(
        texts(&[anna.message().await?, ben.message().await?]),
        ["Somebody rang"; 2]
    );
    Ok(())
}

/// What the home says by itself is in the language of the family. Whoever sends a
/// message says it in their own words.
#[tokio::test]
async fn the_home_speaks_the_language_of_the_family() -> TestResult {
    for (language, file, nothing, new) in [
        (
            Lang::En,
            "You received a file: a.jpg",
            "triggered",
            "New message",
        ),
        (
            Lang::De,
            "Eine Datei ist da: a.jpg",
            "Es gibt etwas Neues",
            "Neue Nachricht",
        ),
        (
            Lang::Tr,
            "Bir dosya geldi: a.jpg",
            "Yeni bir şey var",
            "Yeni mesaj",
        ),
    ] {
        let hub = Hub::start_in(language, Scratch::new()?, HOUSEHOLD, wide()).await?;
        let topic = "/weather";
        let with_file = hub.post("anna", topic)?;
        let with_file = with_file.header("Attach", "https://example.org/a.jpg");
        assert_eq!(json(with_file).await?["message"], file);
        assert_eq!(json(hub.post("anna", topic)?).await?["message"], nothing);
        let as_json = hub.post("anna", "/")?.body(r#"{"topic":"weather"}"#);
        assert_eq!(json(as_json).await?["message"], nothing);
        let poll = hub.post("anna", topic)?.header("X-Poll-ID", "abcdefghijkl");
        assert_eq!(json(poll).await?["message"], new);
        let said = hub.post("anna", topic)?.body("Hello");
        assert_eq!(json(said).await?["message"], "Hello");
    }
    Ok(())
}
