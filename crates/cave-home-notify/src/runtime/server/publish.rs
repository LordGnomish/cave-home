// SPDX-License-Identifier: Apache-2.0
//! Writing messages (<https://docs.ntfy.sh/publish/>).

use super::Server;
use super::params::Params;
use super::refusal::Refusal;
use super::reply::{Reply, json};
use super::sign_in::Caller;
use crate::Topic;
use crate::runtime::message::or_none;
use crate::runtime::message::{Action, Attachment, Event, Message};
use crate::runtime::{
    KEPT_FOR, LONGEST_MESSAGE, LONGEST_TITLE, actions, now, secrets, settings, times,
};
use hyper::body::Incoming;
use hyper::http::request::Parts;
use reqwest::Url;
use serde::Deserialize;

/// The longest body with a message in JSON.
const LONGEST_JSON: usize = 16 * 1024;

/// The bytes of all tags of a message together.
const LONGEST_TAGS: usize = 512;

/// The shortest and the longest time a message can wait.
const SOONEST: u64 = 10;
const LATEST: u64 = 3 * 24 * 60 * 60;

/// What a request says about a message, whichever way it says it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Draft {
    #[serde(deserialize_with = "or_none")]
    topic: String,
    message: Option<String>,
    title: Option<String>,
    #[serde(deserialize_with = "text_or_number")]
    priority: Option<String>,
    #[serde(deserialize_with = "or_none")]
    tags: Vec<String>,
    click: Option<String>,
    icon: Option<String>,
    attach: Option<String>,
    filename: Option<String>,
    #[serde(deserialize_with = "or_none")]
    actions: Vec<Action>,
    #[serde(deserialize_with = "or_none")]
    markdown: bool,
    #[serde(deserialize_with = "text_or_number")]
    delay: Option<String>,
    sequence_id: Option<String>,
    email: Option<String>,
    call: Option<String>,
    cache: Option<String>,
    #[serde(skip)]
    template: Option<String>,
    #[serde(skip)]
    poll_id: Option<String>,
}

/// A text, or a number as one.
fn text_or_number<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Text(String),
        Number(i64),
    }
    let given = Option::<Either>::deserialize(from)?;
    Ok(given.map(|given| match given {
        Either::Text(text) => text,
        Either::Number(number) => number.to_string(),
    }))
}

impl Server {
    /// A message whose text is the body, or stands in the address.
    pub(super) async fn publish(
        &self,
        request: &Parts,
        body: Incoming,
        topic: &str,
        sequence: Option<&str>,
    ) -> Result<Reply, Refusal> {
        let params = Params::of(request);
        let mut draft = Draft::of(&params, topic)?;
        if let Some(sequence) = sequence {
            draft.sequence_id = Some(sequence.to_owned());
        }
        let body = match self.read(body, LONGEST_MESSAGE).await {
            Err(refusal) if refusal == Refusal::too_large() => return Err(Refusal::too_long()),
            body => body?,
        };
        let text = std::str::from_utf8(&body)
            .map_err(|_| Refusal::bad(40011, "the message is not text in UTF-8"))?;
        if !text.is_empty() {
            draft.message = Some(text.to_owned());
        }
        self.deliver(draft).await
    }

    /// A message that is JSON as a whole.
    pub(super) async fn publish_json(
        &self,
        body: Incoming,
        caller: &Caller,
    ) -> Result<Reply, Refusal> {
        let body = self.read(body, LONGEST_JSON).await?;
        // A list would be read as the fields in their order.
        if !body.trim_ascii_start().starts_with(b"{") {
            return Err(Refusal::bad(40017, "this is no message"));
        }
        let mut draft: Draft = serde_json::from_slice(&body)
            .map_err(|error| Refusal::bad(40017, format!("this is no message: {error}")))?;
        if Topic::new(draft.topic.as_str()).is_err() {
            return Err(Refusal::bad(40009, "the topic is missing, or is none"));
        }
        self.may_write(caller, &draft.topic)?;
        draft.actions = actions::checked(std::mem::take(&mut draft.actions))
            .map_err(|error| Refusal::bad(40018, error))?;
        self.deliver(draft).await
    }

    async fn deliver(&self, draft: Draft) -> Result<Reply, Refusal> {
        let message = draft.into_message(now())?;
        let delivered = self.post.publish(message, Vec::new()).await;
        let delivered = delivered
            .map_err(|_| Refusal::too_many(42908, "too many messages wait for their time", None))?;
        Ok(json(&*delivered))
    }

    /// Say that the message `sequence` has been read, or is to go.
    pub(super) async fn mark(
        &self,
        topic: &str,
        sequence: &str,
        event: Event,
    ) -> Result<Reply, Refusal> {
        let now = now();
        let id = secrets::id().map_err(|_| Refusal::broken())?;
        let mut message = Message::new(id, event, topic, now);
        message.sequence_id = Some(checked_sequence(sequence)?);
        message.expires = Some(now + KEPT_FOR);
        let delivered = self.post.publish(message, Vec::new()).await;
        delivered
            .map(|message| json(&*message))
            .map_err(|_| Refusal::broken())
    }
}

/// The name of a message has the form of a topic.
fn checked_sequence(text: &str) -> Result<String, Refusal> {
    Topic::new(text)
        .map(|name| name.as_str().to_owned())
        .map_err(|_| Refusal::bad(40049, "the id of the sequence is none"))
}

impl Draft {
    /// What `params` say about a message on `topic`.
    fn of(params: &Params<'_>, topic: &str) -> Result<Self, Refusal> {
        let actions = params.get(&["x-actions", "actions", "action"]);
        let actions = actions.map(|text| actions::from_text(&text)).transpose();
        let kind = params.get(&["content-type"]).unwrap_or_default();
        let kind = kind.split(';').next().unwrap_or_default().trim();
        let message = params.get(&["x-message", "message", "m"]);
        Ok(Self {
            topic: topic.to_owned(),
            // A header has one line.
            message: message.map(|text| text.replace("\\n", "\n")),
            title: params.get(&["x-title", "title", "ti", "t"]),
            priority: params.get(&["x-priority", "priority", "prio", "p"]),
            tags: params.list(&["x-tags", "tags", "tag", "ta"]),
            click: params.get(&["x-click", "click"]),
            icon: params.get(&["x-icon", "icon"]),
            attach: params.get(&["x-attach", "attach", "a"]),
            filename: params.get(&["x-filename", "filename", "file", "f"]),
            actions: actions
                .map_err(|error| Refusal::bad(40018, error))?
                .unwrap_or_default(),
            markdown: params.is(&["x-markdown", "markdown", "md"], false)
                || kind.eq_ignore_ascii_case("text/markdown"),
            delay: params.get(&["x-delay", "delay", "x-at", "at", "x-in", "in"]),
            sequence_id: params.get(&["x-sequence-id", "sequence-id", "sid"]),
            email: params.get(&["x-email", "x-e-mail", "email", "e-mail", "mail", "e"]),
            call: params.get(&["x-call", "call"]),
            cache: params.get(&["x-cache", "cache"]),
            template: params.get(&["x-template", "template", "tpl"]),
            poll_id: params.get(&["x-poll-id", "poll-id"]),
        })
    }

    /// The message, written at `now`.
    fn into_message(self, now: u64) -> Result<Message, Refusal> {
        let some = |text: Option<String>| text.filter(|text| !text.is_empty());
        // Whoever counts on one of these is to know that it does not happen.
        if some(self.email).is_some() {
            return Err(Refusal::bad(
                40001,
                "this server sends no e-mail for others",
            ));
        }
        if some(self.call).is_some() {
            return Err(Refusal::bad(40032, "this server does not call anybody"));
        }
        if self.template.is_some() {
            return Err(Refusal::bad(40000, "this server knows no templates"));
        }
        let id = secrets::id().map_err(|_| Refusal::broken())?;
        let mut message = Message::new(id, Event::Message, &self.topic, now);
        if let Some(id) = self.poll_id {
            message.event = Event::PollRequest;
            message.text = Some("New message".to_owned());
            message.poll_id = Some(id);
            return Ok(message);
        }
        let is_kept = self
            .cache
            .is_none_or(|text| actions::yes_or_no(&text) != Some(false));
        if let Some(delay) = some(self.delay) {
            message.time = time_of(&delay, now)?;
            if !is_kept {
                return Err(Refusal::bad(40002, "a message for later has to be kept"));
            }
        }
        message.expires = is_kept.then_some(message.time + KEPT_FOR);
        if let Some(sequence) = some(self.sequence_id) {
            message.sequence_id = Some(checked_sequence(&sequence)?);
        }
        message.title = some(self.title);
        if message
            .title
            .as_ref()
            .is_some_and(|it| it.len() > LONGEST_TITLE)
        {
            return Err(Refusal::bad(40057, "the title is longer than 1024 bytes"));
        }
        message.priority = some(self.priority)
            .filter(|text| text != "0")
            .map(|text| {
                settings::priority(&text)
                    .ok_or_else(|| Refusal::bad(40007, "the priority is 1 to 5, or its name"))
            })
            .transpose()?
            .map(crate::Priority::level);
        message.tags = self.tags;
        if message.tags.iter().map(String::len).sum::<usize>() > LONGEST_TAGS {
            return Err(Refusal::bad(40058, "the tags are longer than 512 bytes"));
        }
        message.click = some(self.click);
        message.icon = web_address(some(self.icon), 40021)?;
        message.attachment = attachment(some(self.attach), some(self.filename))?;
        message.actions = self.actions;
        for action in &mut message.actions {
            action.id = secrets::id().map_err(|_| Refusal::broken())?;
        }
        message.content_type = self.markdown.then(|| "text/markdown".to_owned());
        let text = self.message.unwrap_or_default().trim().to_owned();
        if text.len() > LONGEST_MESSAGE {
            return Err(Refusal::too_long());
        }
        message.text = some(Some(text)).or_else(|| Some("triggered".to_owned()));
        Ok(message)
    }
}

/// When a message that is written at `now` is to be delivered.
fn time_of(delay: &str, now: u64) -> Result<u64, Refusal> {
    let time = times::moment(delay, now)
        .ok_or_else(|| Refusal::bad(40004, "a time is `30m`, `2 days`, a date, or a number"))?;
    if time < now + SOONEST {
        return Err(Refusal::bad(
            40005,
            "a message waits for 10 seconds at least",
        ));
    }
    if time > now + LATEST {
        return Err(Refusal::bad(40006, "a message waits for 3 days at most"));
    }
    Ok(time)
}

fn web_address(text: Option<String>, code: u32) -> Result<Option<String>, Refusal> {
    let is_one =
        |text: &str| Url::parse(text).is_ok_and(|url| matches!(url.scheme(), "http" | "https"));
    match text {
        Some(text) if !is_one(&text) => Err(Refusal::bad(code, "this is no address of a file")),
        text => Ok(text),
    }
}

/// The file at the address `attach`, with the name `name` if it has one.
fn attachment(attach: Option<String>, name: Option<String>) -> Result<Option<Attachment>, Refusal> {
    let Some(url) = web_address(attach, 40013)? else {
        // With a name alone the body is a file.
        return name.map_or(Ok(None), |_| Err(Refusal::too_long()));
    };
    let name = name.unwrap_or_else(|| {
        let url = Url::parse(&url).ok();
        let last = url.and_then(|url| Some(url.path_segments()?.next_back()?.to_owned()));
        let last = last.filter(|name| !name.is_empty());
        last.unwrap_or_else(|| "attachment".to_owned())
    });
    Ok(Some(Attachment { name, url }))
}
