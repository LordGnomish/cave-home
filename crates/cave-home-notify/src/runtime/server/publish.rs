// SPDX-License-Identifier: Apache-2.0
//! Writing messages (<https://docs.ntfy.sh/publish/>).

use super::Server;
use super::params::Params;
use super::refusal::Refusal;
use super::reply::{Reply, json};
use super::sign_in::Caller;
use crate::runtime::message::or_none;
use crate::runtime::message::{Action, Attachment, Event, Message};
use crate::runtime::{
    KEPT_FOR, LONGEST_MESSAGE, LONGEST_TITLE, actions, now, secrets, settings, times,
};
use crate::{Lang, Topic};
use hyper::body::Incoming;
use hyper::http::request::Parts;
use reqwest::Url;
use serde::Deserialize;
use serde::de::Error as _;
use serde_json::Value;

/// The longest body with a message in JSON.
const LONGEST_JSON: usize = 16 * 1024;

/// The bytes of all tags of a message together.
const LONGEST_TAGS: usize = 512;

/// The shortest and the longest time a message can wait.
const SOONEST: u64 = 10;
const LATEST: u64 = 3 * 24 * 60 * 60;

/// What a request says about a message, whichever way it says it.
#[derive(Debug)]
struct Draft {
    topic: String,
    message: Option<String>,
    title: Option<String>,
    priority: Option<String>,
    tags: Vec<String>,
    click: Option<String>,
    icon: Option<String>,
    attach: Option<String>,
    filename: Option<String>,
    actions: Vec<Action>,
    markdown: bool,
    delay: Option<String>,
    sequence_id: Option<String>,
    email: Option<String>,
    call: Option<String>,
    is_kept: bool,
    template: Option<String>,
    poll_id: Option<String>,
}

/// A message that is JSON as a whole. What it does not say can stand in a header.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Written {
    #[serde(deserialize_with = "or_none")]
    topic: String,
    #[serde(deserialize_with = "or_none")]
    message: String,
    #[serde(deserialize_with = "or_none")]
    title: String,
    #[serde(deserialize_with = "or_none")]
    priority: i64,
    #[serde(deserialize_with = "or_none")]
    tags: Vec<String>,
    #[serde(deserialize_with = "or_none")]
    click: String,
    #[serde(deserialize_with = "or_none")]
    icon: String,
    #[serde(deserialize_with = "or_none")]
    attach: String,
    #[serde(deserialize_with = "or_none")]
    filename: String,
    #[serde(deserialize_with = "or_none")]
    actions: Vec<Action>,
    #[serde(deserialize_with = "or_none")]
    markdown: bool,
    #[serde(deserialize_with = "or_none")]
    delay: String,
    #[serde(deserialize_with = "or_none")]
    sequence_id: String,
    #[serde(deserialize_with = "or_none")]
    email: String,
    #[serde(deserialize_with = "or_none")]
    call: String,
    #[serde(deserialize_with = "or_none")]
    cache: String,
}

impl Written {
    /// The message in `text`, whatever comes after it.
    fn read(text: &[u8]) -> serde_json::Result<Self> {
        let mut values = serde_json::Deserializer::from_slice(text).into_iter();
        let mut value: Value = values
            .next()
            .ok_or_else(|| serde_json::Error::custom("there is nothing"))??;
        if value.is_null() {
            return Ok(Self::default());
        }
        if !value.is_object() {
            return Err(serde_json::Error::custom("it has no fields"));
        }
        in_small_letters(&mut value);
        let actions = value.get_mut("actions").and_then(Value::as_array_mut);
        actions.into_iter().flatten().for_each(in_small_letters);
        serde_json::from_value(value)
    }

    /// Let what stands here count before the headers of the request.
    fn say(self, params: &mut Params<'_>) -> Result<(), Refusal> {
        let or_nothing = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        let actions = (!self.actions.is_empty()).then(|| serde_json::to_string(&self.actions));
        let actions = actions.transpose().map_err(|_| Refusal::broken())?;
        for (name, value) in [
            ("x-title", or_nothing(&self.title)),
            (
                "x-priority",
                (self.priority != 0).then(|| self.priority.to_string()),
            ),
            ("x-tags", or_nothing(&self.tags.join(","))),
            ("x-click", or_nothing(&self.click)),
            ("x-icon", or_nothing(&self.icon)),
            ("x-attach", or_nothing(&self.attach)),
            ("x-filename", or_nothing(&self.filename)),
            ("x-actions", actions),
            ("x-markdown", self.markdown.then(|| "yes".to_owned())),
            ("x-delay", or_nothing(&self.delay)),
            ("x-sequence-id", or_nothing(&self.sequence_id)),
            ("x-email", or_nothing(&self.email)),
            ("x-call", or_nothing(&self.call)),
            ("x-cache", or_nothing(&self.cache)),
        ] {
            if let Some(value) = value {
                params.set(name, value);
            }
        }
        Ok(())
    }
}

/// The names of the fields of `value` in small letters.
fn in_small_letters(value: &mut Value) {
    if let Value::Object(fields) = value {
        let given = std::mem::take(fields);
        fields.extend(
            given
                .into_iter()
                .map(|(name, it)| (name.to_lowercase(), it)),
        );
    }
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
        request: &Parts,
        body: Incoming,
        caller: &Caller,
    ) -> Result<Reply, Refusal> {
        let body = self.read(body, LONGEST_JSON).await?;
        let mut written = Written::read(&body)
            .map_err(|error| Refusal::bad(40024, format!("this is no message: {error}")))?;
        let topic = std::mem::take(&mut written.topic);
        if Topic::new(topic.as_str()).is_err() {
            return Err(Refusal::bad(40009, "the topic is missing, or is none"));
        }
        self.may_write(caller, &topic)?;
        let message = std::mem::take(&mut written.message);
        let mut params = Params::of(request);
        written.say(&mut params)?;
        let mut draft = Draft::of(&params, &topic)?;
        let message =
            some(Some(message)).unwrap_or_else(|| self.language.without_text().to_owned());
        draft.message = Some(message);
        self.deliver(draft).await
    }

    async fn deliver(&self, draft: Draft) -> Result<Reply, Refusal> {
        let message = draft.into_message(now(), self.language)?;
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

fn some(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.is_empty())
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
            title: params.get(&["x-title", "title", "t"]),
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
            is_kept: params.is(&["x-cache", "cache"], true),
            template: params.get(&["x-template", "template", "tpl"]),
            poll_id: params.get(&["x-poll-id", "poll-id"]),
        })
    }

    /// The message, written at `now`. What it does not say is said in `language`.
    fn into_message(self, now: u64, language: Lang) -> Result<Message, Refusal> {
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
            message.text = Some(language.new_message().to_owned());
            message.poll_id = Some(id);
            return Ok(message);
        }
        if let Some(delay) = some(self.delay) {
            message.time = time_of(&delay, now)?;
            if !self.is_kept {
                return Err(Refusal::bad(40002, "a message for later has to be kept"));
            }
        }
        message.expires = self.is_kept.then_some(message.time + KEPT_FOR);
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
        let text = some(Some(text)).unwrap_or_else(|| {
            let file = message.attachment.as_ref();
            file.map_or_else(
                || language.without_text().to_owned(),
                |file| language.file_came(&file.name),
            )
        });
        message.text = Some(text);
        Ok(message)
    }
}

/// When a message that is written at `now` is to be delivered.
fn time_of(delay: &str, now: u64) -> Result<u64, Refusal> {
    let time = times::moment(delay, now)
        .filter(|time| *time >= now)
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
    let name = name.or_else(|| last_name(&url));
    let name = name.unwrap_or_else(|| "attachment".to_owned());
    Ok(Some(Attachment::elsewhere(name, url)))
}

/// The last name in the path of the address `url`, as people write it.
fn last_name(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let mut bytes = Vec::new();
    let mut rest = url.path().as_bytes();
    while let [first, after @ ..] = rest {
        rest = after;
        bytes.push(if *first == b'%' {
            let digits = std::str::from_utf8(after.get(..2)?).ok()?;
            rest = &after[2..];
            u8::from_str_radix(digits, 16).ok()?
        } else {
            *first
        });
    }
    let path = String::from_utf8_lossy(&bytes);
    let name = path.trim_end_matches('/').rsplit('/').next()?;
    some(Some(name.to_owned()))
}
