// SPDX-License-Identifier: Apache-2.0
//! Reading messages: as they come, and those from before.

use crate::support::HOUSEHOLD;
use crate::support::{Hub, Stream, TestResult, good, json, lines, refused, texts, wide, within};
use cave_home_notify::Limits;
use std::time::{Duration, Instant};

#[tokio::test]
async fn a_line_of_json_for_each_message() -> TestResult {
    let hub = Hub::new().await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    let kind = &phone.answer.headers()["content-type"];
    assert_eq!(kind, "application/x-ndjson; charset=utf-8");
    let open = phone.next().await?;
    assert_eq!(open["event"], "open");
    assert_eq!(open["topic"], "anna");
    let began = Instant::now();
    let sent = hub
        .say("anna", "anna", "The washing machine is done")
        .await?;
    assert_eq!(phone.next().await?, sent);
    assert!(began.elapsed() < Duration::from_secs(1));
    Ok(())
}

#[tokio::test]
async fn events_for_a_browser() -> TestResult {
    let hub = Hub::new().await?;
    let mut page = hub.stream("anna", "/anna/sse").await?;
    let kind = &page.answer.headers()["content-type"];
    assert_eq!(kind, "text/event-stream; charset=utf-8");
    let sent = hub.say("anna", "anna", "Hello").await?;
    assert_eq!(page.line().await?.as_deref(), Some("event: open"));
    let open = page.line().await?.ok_or("the end")?;
    assert!(open.starts_with("data: {"), "{open}");
    assert_eq!(page.line().await?.as_deref(), Some(""));
    let message = page.line().await?.ok_or("the end")?;
    let message = message.strip_prefix("data: ").ok_or("no data")?;
    assert_eq!(lines(message)?, [sent]);
    assert_eq!(page.line().await?.as_deref(), Some(""));
    Ok(())
}

#[tokio::test]
async fn only_the_text() -> TestResult {
    let hub = Hub::new().await?;
    let mut script = hub.stream("anna", "/anna/raw").await?;
    let kind = &script.answer.headers()["content-type"];
    assert_eq!(kind, "text/plain; charset=utf-8");
    hub.say("anna", "anna", "one\ntwo").await?;
    assert_eq!(script.line().await?.as_deref(), Some(""));
    assert_eq!(script.line().await?.as_deref(), Some("one two"));
    Ok(())
}

#[tokio::test]
async fn a_quiet_stream_says_that_it_is_there() -> TestResult {
    let limits = Limits {
        keepalive: Duration::from_millis(100),
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    assert_eq!(phone.next().await?["event"], "open");
    for _ in 0..2 {
        let word = phone.next().await?;
        assert_eq!(word["event"], "keepalive");
        assert_eq!(word["topic"], "anna");
    }
    Ok(())
}

#[tokio::test]
async fn what_somebody_has_missed() -> TestResult {
    let hub = Hub::new().await?;
    let mut ids = Vec::new();
    for text in ["one", "two", "three"] {
        let sent = hub.say("anna", "anna", text).await?;
        ids.push(sent["id"].as_str().unwrap_or_default().to_owned());
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let soon = now.as_secs() + 1000;
    for (query, expected) in [
        ("poll=1".to_owned(), &["one", "two", "three"][..]),
        ("poll=1&since=all".to_owned(), &["one", "two", "three"]),
        ("po=yes&si=10m".to_owned(), &["one", "two", "three"]),
        ("poll=1&since=1".to_owned(), &["one", "two", "three"]),
        (format!("poll=1&since={soon}"), &[]),
        (format!("poll=1&since={}", ids[0]), &["two", "three"]),
        ("poll=1&since=latest".to_owned(), &["three"]),
        ("poll=1&since=none".to_owned(), &[]),
        (format!("poll=1&id={}", ids[1]), &["two"]),
    ] {
        let found = hub.poll("anna", &format!("/anna/json?{query}")).await?;
        assert_eq!(texts(&found), expected, "{query}");
    }
    // What was missed first, and then what comes.
    let mut phone = hub
        .stream("anna", &format!("/anna/json?since={}", ids[1]))
        .await?;
    assert_eq!(phone.message().await?["message"], "three");
    hub.say("anna", "anna", "four").await?;
    assert_eq!(phone.message().await?["message"], "four");
    // Parameters can be headers.
    let request = hub
        .get("anna", "/anna/json")?
        .header("X-Poll", "1")
        .header("Since", "latest");
    let found = lines(&within(good(request).await?.text()).await??)?;
    assert_eq!(texts(&found), ["four"]);
    let request = hub.get("anna", "/anna/json?since=yesterday")?;
    assert_eq!(refused(request).await?, (400, 40008));
    Ok(())
}

#[tokio::test]
async fn only_what_somebody_asks_for() -> TestResult {
    let hub = Hub::new().await?;
    for (title, priority, tags, text) in [
        ("Cellar", "5", "water,cellar", "wet"),
        ("Garden", "3", "water", "dry"),
        ("Garden", "", "", "green"),
    ] {
        let request = hub
            .post("anna", "/anna")?
            .header("Title", title)
            .header("Priority", priority)
            .header("Tags", tags);
        json(request.body(text)).await?;
    }
    for (query, expected) in [
        ("title=Garden", &["dry", "green"][..]),
        ("message=wet", &["wet"]),
        ("priority=high,urgent", &["wet"]),
        ("priority=3", &["dry", "green"]),
        ("tags=water", &["wet", "dry"]),
        ("tags=water,cellar", &["wet"]),
        ("title=Garden&tags=water", &["dry"]),
        ("title=garden", &[]),
    ] {
        let found = hub
            .poll("anna", &format!("/anna/json?poll=1&{query}"))
            .await?;
        assert_eq!(texts(&found), expected, "{query}");
    }
    let mut phone = hub.stream("anna", "/anna/json?p=max").await?;
    hub.say("anna", "anna", "quiet").await?;
    json(hub.post("anna", "/anna")?.header("p", "5").body("loud")).await?;
    assert_eq!(phone.message().await?["message"], "loud");
    let request = hub.get("anna", "/anna/json?p=loud")?;
    assert_eq!(refused(request).await?, (400, 40007));
    Ok(())
}

#[tokio::test]
async fn several_topics_in_one_stream() -> TestResult {
    let hub = Hub::new().await?;
    hub.say("anna", "anna", "one").await?;
    hub.say("gate", "doorbell", "two").await?;
    hub.say("anna", "anna", "three").await?;
    let found = hub.poll("anna", "/doorbell,anna,anna/json?poll=1").await?;
    assert_eq!(texts(&found), ["one", "two", "three"]);
    Ok(())
}

/// A phone that is far behind gets everything, in the end.
#[tokio::test]
async fn many_messages_at_once() -> TestResult {
    let hub = Hub::new().await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    for number in 0..400 {
        hub.say("anna", "anna", &number.to_string()).await?;
    }
    for number in 0..400 {
        assert_eq!(phone.message().await?["message"], number.to_string());
    }
    Ok(())
}

#[tokio::test]
async fn a_stop_ends_the_streams() -> TestResult {
    let hub = Hub::new().await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    let mut page: Stream = hub.stream("ben", "/ben/sse").await?;
    let began = Instant::now();
    hub.stop().await?;
    assert!(began.elapsed() < Duration::from_secs(4));
    while phone.line().await?.is_some() {}
    while page.line().await?.is_some() {}
    Ok(())
}
