// SPDX-License-Identifier: Apache-2.0
//! Topics: whom a message is from, and where one for a device goes.
//!
//! The topic of a message is what the device has in its setting `FullTopic`,
//! followed by the name of the message: with the default `%prefix%/%topic%/`
//! a lamp says `stat/lamp/RESULT` (documentation, MQTT, "`FullTopic`"). The
//! prefix is `cmnd` for what a device is told, `stat` for what it answers and
//! `tele` for what it says by itself.
//!
//! A household can change the three prefixes too. This crate knows the
//! documented defaults only.

use crate::text::is_short_enough;
use std::fmt;
use std::str::FromStr;

/// What a device is told.
const COMMAND: &str = "cmnd";
/// What it answers.
const STATUS: &str = "stat";
/// What it says by itself.
const TELEMETRY: &str = "tele";

/// The topics that every device listens to: the default `GroupTopic`
/// `tasmotas` (documentation, MQTT, "`GroupTopic`"), and `sonoffs`, which the
/// examples of older versions have. A device with such a topic of its own
/// could not be told anything without telling all the others.
const FOR_EVERY_DEVICE: [&str; 2] = ["tasmotas", "sonoffs"];

/// The longest `FullTopic` (documentation, MQTT, "`FullTopic`").
const LONGEST_FULL_TOPIC: usize = 100;

const PREFIX_TOKEN: &str = "%prefix%";
const TOPIC_TOKEN: &str = "%topic%";

/// How the devices of a household put their topics together: their setting
/// `FullTopic`.
///
/// [`FullTopic::default`] is what a device has unless somebody changed it.
/// Any other layout is made from the text of the setting, with
/// [`str::parse`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullTopic {
    levels: Vec<Level>,
}

/// One part of a topic, between two slashes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Level {
    Prefix,
    Device,
    Word(String),
}

/// Why a text is no [`FullTopic`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FullTopicError {
    /// The token is not in it. Without `%prefix%` a command could not be told
    /// from an answer, without `%topic%` one device not from another.
    #[error("`{0}` is missing")]
    Missing(&'static str),
    /// The token is in it more than once.
    #[error("`{0}` is there twice")]
    Twice(&'static str),
    /// A part that cannot be in a topic, or a token that this crate does not
    /// know: `%hostname%`, `%id%`, or one that shares its part with something
    /// else.
    #[error("the part `{0}` cannot be used")]
    Unusable(String),
    /// Longer than the setting can be.
    #[error("it is longer than {LONGEST_FULL_TOPIC} characters")]
    TooLong,
}

impl Default for FullTopic {
    /// `%prefix%/%topic%/`.
    fn default() -> Self {
        Self {
            levels: vec![Level::Prefix, Level::Device],
        }
    }
}

impl FullTopic {
    /// `%topic%/%prefix%/`, the other order in use: that of devices that were
    /// set up for discovery before version 8.2 (documentation,
    /// Tasmota-Device-Manager and Home-Assistant).
    #[must_use]
    pub fn device_first() -> Self {
        Self {
            levels: vec![Level::Device, Level::Prefix],
        }
    }

    /// What a hub subscribes to: everything that devices with this layout
    /// answer and say by themselves. What they are told is not in it.
    ///
    /// A device whose topic has a slash in it is not heard. The documentation
    /// recommends a single word, and `FullTopic` for the rest.
    #[must_use]
    pub fn filters(&self) -> [String; 2] {
        [STATUS, TELEMETRY].map(|prefix| self.write(prefix, "+", "+"))
    }

    /// The message a hub has received, if it is from a device with this
    /// layout. `retained` is the flag of that name: the message was kept for
    /// new subscribers and may be old.
    ///
    /// # Errors
    /// [`TopicError::NotFromADevice`] for a topic that is made differently,
    /// and the other errors for a device whose name cannot be told from
    /// something else.
    pub fn incoming<'m>(
        &self,
        topic: &'m str,
        payload: &'m [u8],
        retained: bool,
    ) -> Result<Incoming<'m>, TopicError> {
        let mut parts = topic.split('/');
        let mut by_itself = false;
        let mut device = "";
        for level in &self.levels {
            let part = parts.next().ok_or(TopicError::NotFromADevice)?;
            match level {
                Level::Prefix if part == STATUS => by_itself = false,
                Level::Prefix if part == TELEMETRY => by_itself = true,
                Level::Device => device = part,
                Level::Word(word) if word == part => {}
                Level::Prefix | Level::Word(_) => return Err(TopicError::NotFromADevice),
            }
        }
        match (parts.next(), parts.next()) {
            (Some(about), None) if !about.is_empty() => Ok(Incoming {
                device: DeviceTopic::new(device)?,
                by_itself,
                about,
                payload,
                retained,
            }),
            _ => Err(TopicError::NotFromADevice),
        }
    }

    fn write(&self, prefix: &str, device: &str, about: &str) -> String {
        let mut topic = String::new();
        for level in &self.levels {
            topic.push_str(match level {
                Level::Prefix => prefix,
                Level::Device => device,
                Level::Word(word) => word,
            });
            topic.push('/');
        }
        topic.push_str(about);
        topic
    }
}

/// The text of the setting.
impl fmt::Display for FullTopic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.write(PREFIX_TOKEN, TOPIC_TOKEN, ""))
    }
}

impl FromStr for FullTopic {
    type Err = FullTopicError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.chars().count() > LONGEST_FULL_TOPIC {
            return Err(FullTopicError::TooLong);
        }
        let mut levels = Vec::new();
        for part in text.strip_suffix('/').unwrap_or(text).split('/') {
            levels.push(match part {
                PREFIX_TOKEN => Level::Prefix,
                TOPIC_TOKEN => Level::Device,
                word if is_one_level(word) && !word.contains('%') => Level::Word(word.to_owned()),
                other => return Err(FullTopicError::Unusable(other.to_owned())),
            });
        }
        for (token, name) in [(Level::Prefix, PREFIX_TOKEN), (Level::Device, TOPIC_TOKEN)] {
            match levels.iter().filter(|level| **level == token).count() {
                0 => return Err(FullTopicError::Missing(name)),
                1 => {}
                _ => return Err(FullTopicError::Twice(name)),
            }
        }
        Ok(Self { levels })
    }
}

/// Whether `text` can stand between two slashes of a topic: it is not empty
/// and has no slash, no wildcard and no U+0000 in it (MQTT 5.0 and 3.1.1,
/// §4.7).
fn is_one_level(text: &str) -> bool {
    !text.is_empty() && !text.contains(['/', '+', '#', '\0'])
}

/// The topic of one device: its setting `Topic`, a name like `lamp` or
/// `tasmota_005301`.
///
/// It says where a device is reached, not who it is: a household can give it
/// another one at any time.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceTopic(String);

/// Why a message has no device, or a text cannot be the topic of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TopicError {
    /// The topic is not that of a message of a device.
    #[error("this is not a message of a device")]
    NotFromADevice,
    /// Empty, too long, or with characters that a topic cannot have.
    #[error("this cannot be the topic of a device")]
    NotATopic,
    /// `cmnd`, `stat` or `tele`: with the two orders in use, a message could
    /// be from this device or from another one.
    #[error("the topic of the device is one of the words that every topic has")]
    LikeAPrefix,
    /// Every device listens to it. What is meant for one would reach all.
    #[error("the topic of the device is the one that all devices listen to")]
    ForEveryDevice,
}

impl DeviceTopic {
    /// The topic `text` of a device.
    ///
    /// # Errors
    /// When no device can have it, or when it cannot be told from something
    /// else.
    pub fn new(text: &str) -> Result<Self, TopicError> {
        if !is_one_level(text) || !is_short_enough(text) {
            return Err(TopicError::NotATopic);
        }
        if [COMMAND, STATUS, TELEMETRY].contains(&text) {
            return Err(TopicError::LikeAPrefix);
        }
        if FOR_EVERY_DEVICE.contains(&text) {
            return Err(TopicError::ForEveryDevice);
        }
        Ok(Self(text.to_owned()))
    }

    /// The text of the setting.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DeviceTopic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A message of a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming<'m> {
    device: DeviceTopic,
    /// On `tele`, not on `stat`.
    by_itself: bool,
    /// The last part of the topic, the name of the message.
    about: &'m str,
    payload: &'m [u8],
    retained: bool,
}

impl Incoming<'_> {
    /// The device it is from.
    #[must_use]
    pub const fn device(&self) -> &DeviceTopic {
        &self.device
    }

    /// Whether a hub that does not know the device should begin to get to
    /// know it: this is a message that only a device sends, its `LWT`, or its
    /// regular report for a device that is set not to have anything retained
    /// (`SetOption104`).
    ///
    /// Other topics are no proof. A household can have its devices publish
    /// anything anywhere, and the documentation shows how.
    #[must_use]
    pub fn introduces_a_device(&self) -> bool {
        match self.about {
            _ if !self.by_itself => false,
            "LWT" => matches!(self.payload, b"Online" | b"Offline"),
            "STATE" => matches!(
                serde_json::from_slice(self.payload),
                Ok(serde_json::Value::Object(_))
            ),
            _ => false,
        }
    }
}
