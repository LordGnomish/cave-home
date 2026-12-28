// SPDX-License-Identifier: Apache-2.0
//! The same questions to this server as to a real ntfy, whose answers stand in
//! `recorded/ntfy.jsonl`. `examples/record_ntfy.rs` writes them down.

use crate::support::{HOUSEHOLD, Hub, TestError, TestResult, send, wide, within};
use reqwest::Method;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

const RECORDED: &str = include_str!("recorded/ntfy.jsonl");

/// How far apart two times may be that mean the same, in seconds: a busy
/// computer needs a while for all the questions.
const APART: i64 = 600;

/// Topics for everybody, besides those of the household.
const MORE: &str = "  - {name: garden, read: everybody, write: everybody}
  - {name: cellar, read: everybody, write: everybody}
  - {name: attic, read: everybody, write: everybody}
";

/// What a server says, without what is another each time.
#[derive(Debug, Clone, PartialEq)]
struct Answer {
    status: u64,
    kind: Value,
    lines: Vec<Value>,
}

impl Answer {
    /// `body` is what was said to a question that was asked at the time `at`.
    fn of(status: u64, kind: Value, body: &str, at: i64) -> Self {
        let lines = body.lines().map(|line| {
            let text = line.strip_prefix("data: ").unwrap_or(line);
            serde_json::from_str(text).map_or_else(|_| json!(line), |said| plain(said, at))
        });
        Self {
            status,
            kind,
            lines: lines.collect(),
        }
    }
}

/// `said` with a word in the place of each id, and with times as they are to `at`.
fn plain(mut said: Value, at: i64) -> Value {
    let Some(fields) = said.as_object_mut() else {
        return said;
    };
    // The sentences are for people, and this home has its own.
    if fields.contains_key("error") {
        fields.remove("link");
        fields.insert("error".to_owned(), json!("…"));
        return said;
    }
    if fields.contains_key("id") {
        fields.insert("id".to_owned(), json!("an id"));
    }
    if let Some(time) = fields.get("time").and_then(Value::as_i64) {
        if let Some(expires) = fields.get("expires").and_then(Value::as_i64) {
            fields.insert("expires".to_owned(), json!(expires - time));
        }
        let later = (time - at + APART / 2).div_euclid(APART);
        fields.insert("time".to_owned(), json!(later));
    }
    let actions = fields.get_mut("actions").and_then(Value::as_array_mut);
    for action in actions.into_iter().flatten() {
        action["id"] = json!("an id");
    }
    said
}

/// What this server says to `ask`.
async fn ours(hub: &Hub, ask: &Value) -> Result<Answer, TestError> {
    let text = |name: &str| ask[name].as_str();
    let method: Method = text("method").unwrap_or("GET").parse()?;
    let path = text("path").ok_or("a question without a path")?;
    let mut request = hub.http.request(method, hub.url(path));
    if let Some(name) = text("as") {
        request = request.bearer_auth(hub.token(name)?);
    }
    for (name, value) in ask["headers"].as_object().into_iter().flatten() {
        let value = value.as_str().ok_or("a header is a text")?;
        request = request.header(name, value.as_bytes());
    }
    if let Some(body) = text("body") {
        request = request.body(body.to_owned());
    }
    let at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let given = send(request).await?;
    let status = given.status().as_u16().into();
    let kind = given.headers().get("content-type");
    let kind = kind.map(|kind| kind.to_str()).transpose()?;
    let kind = json!(kind);
    let body = within(given.text()).await??;
    Ok(Answer::of(status, kind, &body, at.try_into()?))
}

/// The newest ntfy is asked: whoever names another version in the manifest asks
/// that one.
#[test]
fn the_version_is_that_of_the_manifest() -> TestResult {
    let first = RECORDED.lines().next().ok_or("nothing is recorded")?;
    let first: Value = serde_json::from_str(first)?;
    let version = first["version"].as_str().ok_or("no version")?;
    let manifest = include_str!("../../parity.manifest.toml");
    let named = manifest
        .lines()
        .find_map(|line| line.strip_prefix("upstream_release = \""))
        .ok_or("no version in the manifest")?;
    assert!(named.starts_with(&format!("{version} + ")), "{named}");
    Ok(())
}

#[tokio::test]
async fn the_answers_are_those_of_ntfy() -> TestResult {
    let hub = Hub::with(&format!("{HOUSEHOLD}{MORE}"), wide()).await?;
    let mut others = Vec::new();
    for line in RECORDED.lines().skip(1) {
        let line: Value = serde_json::from_str(line)?;
        let (ask, answer) = (&line["ask"], &line["answer"]);
        let status = answer["status"].as_u64().ok_or("no status")?;
        let body = answer["body"].as_str().ok_or("no body")?;
        let at = answer["at"].as_i64().ok_or("no time")?;
        let theirs = Answer::of(status, answer["type"].clone(), body, at);
        let ours = ours(&hub, ask).await?;
        let is_right = line.get("here").map_or_else(
            || ours == theirs,
            |here| {
                // Something else on purpose. If it is not any more, `here` goes.
                let code = ours.lines.first().map(|said| &said["code"]);
                ours != theirs
                    && here["why"].is_string()
                    && here["status"] == ours.status
                    && here["code"] == *code.unwrap_or(&Value::Null)
            },
        );
        if !is_right {
            others.push(format!("{ask}\n  ntfy: {theirs:?}\n  here: {ours:?}"));
        }
    }
    assert!(
        others.is_empty(),
        "{}:\n{}",
        others.len(),
        others.join("\n")
    );
    Ok(())
}
