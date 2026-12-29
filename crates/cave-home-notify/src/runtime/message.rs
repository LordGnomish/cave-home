// SPDX-License-Identifier: Apache-2.0
//! A message in the form ntfy documents
//! (<https://docs.ntfy.sh/subscribe/api/#json-message-format>).

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

/// What a line of the stream says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    /// The stream begins.
    Open,
    /// The stream is still there.
    Keepalive,
    Message,
    /// The message with this `sequence_id` is to disappear.
    MessageDelete,
    /// The message with this `sequence_id` has been read.
    MessageClear,
    /// There is something to fetch from another server.
    PollRequest,
}

impl Event {
    /// Whether it is about a message, and not about the stream.
    pub const fn is_about_message(self) -> bool {
        matches!(
            self,
            Self::Message | Self::MessageDelete | Self::MessageClear
        )
    }
}

/// One message, or a word about the stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    /// What it replaces, unless that is only itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence_id: Option<String>,
    /// When it is delivered, in seconds since 1970.
    pub time: u64,
    /// Until when it is kept. One that is not kept has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u64>,
    pub event: Event,
    pub topic: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, rename = "message", skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// 1 to 5. None is 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub click: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment: Option<Attachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
}

impl Message {
    /// `event` on `topic` at `time`, with nothing in it.
    pub fn new(id: String, event: Event, topic: &str, time: u64) -> Self {
        Self {
            id,
            sequence_id: None,
            time,
            expires: None,
            event,
            topic: topic.to_owned(),
            title: None,
            text: None,
            priority: None,
            tags: Vec::new(),
            click: None,
            icon: None,
            actions: Vec::new(),
            attachment: None,
            poll_id: None,
            content_type: None,
        }
    }

    /// Without a picture that only the hub has.
    pub fn forget_picture(&mut self) {
        self.attachment.take_if(|file| file.is_of_the_home());
    }

    /// What other messages replace it by.
    pub fn sequence(&self) -> &str {
        self.sequence_id.as_deref().unwrap_or(&self.id)
    }

    /// About how much room it takes: everything in it that has no fixed size.
    pub fn size(&self) -> usize {
        let text = |text: &Option<String>| text.as_ref().map_or(0, String::len);
        let actions: usize = self.actions.iter().map(Action::size).sum();
        let attachment = self
            .attachment
            .as_ref()
            .map_or(0, |file| file.name.len() + file.url.len());
        self.id.len()
            + self.topic.len()
            + text(&self.sequence_id)
            + text(&self.title)
            + text(&self.text)
            + self.tags.iter().map(String::len).sum::<usize>()
            + text(&self.click)
            + text(&self.icon)
            + actions
            + attachment
            + text(&self.poll_id)
            + text(&self.content_type)
    }
}

/// A file that a message points to: somewhere else, or a picture of the home, which
/// ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    pub url: String,
    /// `image/jpeg`, say.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// In bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Until when it can be fetched, in seconds since 1970. Only a picture of the
    /// home has an end that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u64>,
}

impl Attachment {
    /// The file with the name `name` at the address `url`, somewhere else.
    pub const fn elsewhere(name: String, url: String) -> Self {
        Self {
            name,
            url,
            kind: None,
            size: None,
            expires: None,
        }
    }

    /// Whether the hub has it, in its memory only.
    pub const fn is_of_the_home(&self) -> bool {
        self.expires.is_some()
    }
}

/// What `null` stands for: nothing, as if it was left out. Some programs write
/// down what they do not have.
pub fn or_none<'de, D, T>(from: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::<T>::deserialize(from).map(Option::unwrap_or_default)
}

/// A button (<https://docs.ntfy.sh/publish/#action-buttons>).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    #[serde(default, deserialize_with = "or_none")]
    pub id: String,
    /// `view`, `http`, `broadcast` or `copy`.
    #[serde(default, rename = "action", deserialize_with = "or_none")]
    pub kind: String,
    #[serde(default, deserialize_with = "or_none")]
    pub label: String,
    /// Whether the message goes away when the button has been pressed.
    #[serde(default, deserialize_with = "or_none")]
    pub clear: bool,
    #[serde(
        default,
        deserialize_with = "or_none",
        skip_serializing_if = "String::is_empty"
    )]
    pub url: String,
    #[serde(
        default,
        deserialize_with = "or_none",
        skip_serializing_if = "String::is_empty"
    )]
    pub method: String,
    #[serde(
        default,
        deserialize_with = "or_none",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub headers: BTreeMap<String, String>,
    #[serde(
        default,
        deserialize_with = "or_none",
        skip_serializing_if = "String::is_empty"
    )]
    pub body: String,
    #[serde(
        default,
        deserialize_with = "or_none",
        skip_serializing_if = "String::is_empty"
    )]
    pub intent: String,
    #[serde(
        default,
        deserialize_with = "or_none",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub extras: BTreeMap<String, String>,
    #[serde(
        default,
        deserialize_with = "or_none",
        skip_serializing_if = "String::is_empty"
    )]
    pub value: String,
}

impl Action {
    fn size(&self) -> usize {
        let pairs = |pairs: &BTreeMap<String, String>| -> usize {
            pairs
                .iter()
                .map(|(name, value)| name.len() + value.len())
                .sum()
        };
        [
            &self.id,
            &self.kind,
            &self.label,
            &self.url,
            &self.method,
            &self.body,
            &self.intent,
            &self.value,
        ]
        .into_iter()
        .map(String::len)
        .sum::<usize>()
            + pairs(&self.headers)
            + pairs(&self.extras)
    }
}
