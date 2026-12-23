// SPDX-License-Identifier: Apache-2.0
//! Messages for later, messages from before, and a restart in between.

use crate::support::{HOUSEHOLD, Hub, Scratch, TestError, TestResult, json, refused, texts, wide};
use cave_home_notify::{Limits, MESSAGES_FILE};
use reqwest::Method;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn now() -> Result<u64, TestError> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

#[tokio::test]
async fn messages_are_there_after_a_restart() -> TestResult {
    let hub = Hub::new().await?;
    let sent = hub.say("anna", "anna", "The cellar is wet").await?;
    let hub = Hub::start(hub.stop().await?, HOUSEHOLD, wide()).await?;
    assert_eq!(hub.poll("anna", "/anna/json?poll=1").await?, [sent]);
    Ok(())
}

/// After twelve hours a message is gone, and not before.
#[tokio::test]
async fn messages_are_kept_for_twelve_hours() -> TestResult {
    const HOUR: u64 = 60 * 60;
    let scratch = Scratch::new()?;
    let mut lines = String::new();
    for (id, age) in [("AAAAAAAAAAAA", 13), ("BBBBBBBBBBBB", 11)] {
        let time = now()? - age * HOUR;
        let written = json!({ "written": { "message": {
            "id": id, "time": time, "expires": time + 12 * HOUR,
            "event": "message", "topic": "anna", "message": age.to_string(),
        } } });
        lines += &written.to_string();
        lines.push('\n');
    }
    scratch.write(MESSAGES_FILE, &lines)?;
    let hub = Hub::start(scratch, HOUSEHOLD, wide()).await?;
    assert_eq!(texts(&hub.poll("anna", "/anna/json?poll=1").await?), ["11"]);
    Ok(())
}

#[tokio::test]
async fn a_topic_keeps_so_many() -> TestResult {
    let limits = Limits {
        kept_messages: 2,
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    hub.say("ben", "ben", "mine").await?;
    for text in ["one", "two", "three"] {
        hub.say("anna", "anna", text).await?;
    }
    assert_eq!(
        texts(&hub.poll("anna", "/anna/json?poll=1").await?),
        ["two", "three"]
    );
    assert_eq!(texts(&hub.poll("ben", "/ben/json?poll=1").await?), ["mine"]);
    Ok(())
}

#[tokio::test]
async fn a_message_for_later() -> TestResult {
    let hub = Hub::new().await?;
    let mut phone = hub.stream("anna", "/anna/json").await?;
    let later = now()? + 3600;
    let date = time::OffsetDateTime::from_unix_timestamp(i64::try_from(later)?)?;
    let date = date.format(&time::format_description::well_known::Rfc3339)?;
    for (name, value) in [
        ("Delay", later.to_string()),
        ("At", date),
        ("In", "1h".to_owned()),
    ] {
        let request = hub.post("anna", "/anna")?.header(name, &value).body(name);
        let sent = json(request).await?;
        let time = sent["time"].as_u64().ok_or("no time")?;
        assert!((later..later + 60).contains(&time), "{name}: {value}");
        assert_eq!(sent["expires"], time + 12 * 3600);
    }
    // Nobody gets them before, unless they ask for them.
    hub.say("anna", "anna", "now").await?;
    assert_eq!(phone.message().await?["message"], "now");
    assert_eq!(
        texts(&hub.poll("anna", "/anna/json?poll=1").await?),
        ["now"]
    );
    let all = hub.poll("anna", "/anna/json?poll=1&sched=1").await?;
    assert_eq!(all.len(), 4);
    assert_eq!(all[0]["message"], "now");
    let request = hub
        .post("anna", "/anna")?
        .header("In", "1h")
        .header("Cache", "no");
    assert_eq!(refused(request).await?, (400, 40002));
    Ok(())
}

/// A warning that comes when nobody puts it off any more.
#[tokio::test]
async fn a_message_for_later_is_put_off_and_called_off() -> TestResult {
    let hub = Hub::new().await?;
    for text in ["one", "two"] {
        json(
            hub.post("anna", "/anna/alive")?
                .header("In", "10m")
                .body(text),
        )
        .await?;
    }
    let waiting = hub.poll("anna", "/anna/json?poll=1&scheduled=1").await?;
    assert_eq!(texts(&waiting), ["two"]);
    let request = hub.http.request(Method::DELETE, hub.url("/anna/alive"));
    json(request.bearer_auth(hub.token("anna")?)).await?;
    let left = hub.poll("anna", "/anna/json?poll=1&scheduled=1").await?;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["event"], "message_delete");
    Ok(())
}

/// The time of the message came while the hub was off.
#[tokio::test]
async fn a_message_for_later_survives_a_restart() -> TestResult {
    let hub = Hub::new().await?;
    let scratch = hub.stop().await?;
    let time = now()? + 1;
    let written = json!({ "written": { "waiting": true, "message": {
        "id": "AAAAAAAAAAAA", "time": time, "expires": time + 3600,
        "event": "message", "topic": "anna", "message": "Feed the cat",
    } } });
    scratch.write(MESSAGES_FILE, &format!("{written}\n"))?;
    let hub = Hub::start(scratch, HOUSEHOLD, wide()).await?;
    let mut phone = hub.stream("anna", "/anna/json?since=all").await?;
    assert_eq!(phone.message().await?["message"], "Feed the cat");
    assert!(now()? >= time);
    Ok(())
}

#[tokio::test]
async fn a_topic_has_so_many_for_later() -> TestResult {
    let limits = Limits {
        waiting_messages: 1,
        ..wide()
    };
    let hub = Hub::with(HOUSEHOLD, limits).await?;
    let later = |name| -> Result<_, TestError> {
        Ok(hub.post(name, &format!("/{name}"))?.header("In", "1h"))
    };
    json(later("anna")?).await?;
    assert_eq!(refused(later("anna")?).await?, (429, 42908));
    json(later("ben")?).await?;
    Ok(())
}
