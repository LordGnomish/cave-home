// SPDX-License-Identifier: Apache-2.0
//! Other ways out of the home: another server for the ntfy app, a web
//! address, e-mail, and the server that wakes iPhones.
//!
//! What goes out waits in a file of its own for each way, so that nothing is
//! lost while the internet is away or the hub starts again, and so that one
//! server that does not answer holds up no other. The messages of one way go
//! out one after the other. A message that was on its way when the hub was
//! stopped goes out again: it may arrive twice, and does not get lost.

mod send;

use super::accounts::sha256;
use super::journal::{self, Journal};
use super::limits::Limits;
use super::message::{Event, Message};
use super::settings::{Person, Settings};
use super::{KEPT_FOR, now, server};
use crate::{Channel, Notification, Priority, Subscriber, Topic, route};
use parking_lot::Mutex;
use send::{Failure, Sender};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};

/// The names of the files with what waits begin with this.
const FILES: &str = "notifications-outbox-";

/// What the way to the server for iPhones is called: no other way can have
/// this name.
const IPHONES: &str = "upstream-base-url";

/// How many messages wait for one way. When there are more, the oldest one is
/// given up.
const MOST: usize = 200;

/// The longest pause between two attempts.
const LONGEST_PAUSE: Duration = Duration::from_secs(10 * 60);

/// How long an iPhone is worth waking, in seconds. It looks by itself after a
/// while.
const WAKE_FOR: u64 = 10 * 60;

/// Something that goes out, and until when it is worth it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Parcel {
    until: u64,
    message: Arc<Message>,
}

/// One line in the file of a way.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Line {
    Added(Parcel),
    /// The first of the message with this id has gone out, or was given up.
    Done(String),
}

/// One way, with what waits for it.
struct Lane {
    name: String,
    sender: Sender,
    waiting: Arc<Mutex<VecDeque<Parcel>>>,
    journal: Journal,
    added: Notify,
    patience: Duration,
    first_pause: Duration,
}

/// All ways out.
pub struct Ways {
    lanes: Vec<Arc<Lane>>,
    /// Who takes which way: the topic is that of a person, the name that of
    /// the way.
    takers: Vec<Subscriber>,
    /// Where the phones find the hub.
    address: String,
}

impl Ways {
    /// The ways in `settings`, with what waits for them in `folder`.
    ///
    /// # Errors
    /// The name of a way that cannot be used, and why.
    pub fn open(
        folder: &Path,
        settings: &Settings,
        limits: &Limits,
    ) -> Result<Self, (String, String)> {
        let mut lanes = Vec::new();
        for way in &settings.ways {
            let sender = Sender::new(way, limits.delivery_patience)
                .map_err(|why| (way.name.clone(), why))?;
            lanes.push((way.name.clone(), sender));
        }
        if let Some(upstream) = &settings.upstream {
            let sender = Sender::for_iphones(upstream, limits.delivery_patience)
                .map_err(|why| (IPHONES.to_owned(), why))?;
            lanes.push((IPHONES.to_owned(), sender));
            tracing::warn!(
                target: "cave_home_notify",
                "iPhones are woken by {upstream}: for each message it learns that there is one, \
                 its number, a code made of the address and the name of the topic, and the \
                 internet address of your home — not what the message says"
            );
        }
        let names: Vec<&str> = lanes.iter().map(|(name, _)| name.as_str()).collect();
        let no_file = |reason: io::Error| (folder.display().to_string(), reason.to_string());
        remove_others(folder, &names).map_err(no_file)?;
        let lanes = lanes.into_iter().map(|(name, sender)| {
            let lane = Lane::open(folder, &name, sender, limits);
            lane.map(Arc::new)
                .map_err(|error| (name, error.to_string()))
        });
        Ok(Self {
            lanes: lanes.collect::<Result<_, _>>()?,
            takers: settings.people.iter().flat_map(takers).collect(),
            address: settings.address.clone(),
        })
    }

    /// Send `message` on its ways. It waits for nothing.
    pub fn take(&self, message: &Arc<Message>) {
        if message.event != Event::Message {
            return;
        }
        let Ok(topic) = Topic::new(message.topic.as_str()) else {
            return;
        };
        let priority = message.priority.and_then(Priority::from_level);
        let notification = Notification::new(topic, "", "", message.time)
            .with_priority(priority.unwrap_or_default());
        let plan = route(&notification, &self.takers);
        for name in plan.recipients() {
            if let Some(lane) = self.lanes.iter().find(|lane| lane.name == name) {
                lane.add(Parcel {
                    until: now() + KEPT_FOR,
                    message: Arc::new(self.for_others(message)),
                });
            }
        }
        if let Some(lane) = self.lanes.iter().find(|lane| lane.name == IPHONES) {
            let code = sha256(format!("{}/{}", self.address, message.topic).as_bytes());
            lane.add(Parcel {
                until: now() + WAKE_FOR,
                // Nothing else is written down either.
                message: Arc::new(Message::new(
                    message.id.clone(),
                    Event::PollRequest,
                    &code,
                    message.time,
                )),
            });
        }
    }

    /// `message` without the buttons that answer: whoever has one of those
    /// can press it, and other servers are not to.
    fn for_others(&self, message: &Message) -> Message {
        let answer = format!("{}{}", self.address, server::ANSWER_PATH);
        let mut message = message.clone();
        message.actions.retain(|action| action.url != answer);
        message
    }

    /// What has to run for each way, for ever.
    pub fn runs(&self) -> impl Iterator<Item = impl Future<Output = ()> + Send + 'static> {
        self.lanes.iter().cloned().map(Lane::run)
    }

    /// Wait until everything is on the disk. What comes later is not kept.
    pub fn close(&self) {
        for lane in &self.lanes {
            lane.journal.close();
        }
    }
}

/// The ways that the messages of `person` take.
fn takers(person: &Person) -> Vec<Subscriber> {
    let taker = |(way, from): &(String, Priority)| {
        let topic = Topic::new(person.id.as_str()).ok()?;
        // The channel is part of the way.
        Some(Subscriber::new(
            way.as_str(),
            topic,
            *from,
            [Channel::Webhook],
        ))
    };
    person.also.iter().filter_map(taker).collect()
}

/// Remove the files of ways that are not among `names` any more: nobody would
/// ever send or forget what is in them.
fn remove_others(folder: &Path, names: &[&str]) -> io::Result<()> {
    for file in fs::read_dir(folder)? {
        let file = file?;
        let name = file.file_name();
        let way = name.to_str().and_then(|name| name.strip_prefix(FILES));
        let way = way.and_then(|name| name.strip_suffix(".jsonl"));
        if way.is_some_and(|way| !names.contains(&way)) {
            fs::remove_file(file.path())?;
        }
    }
    Ok(())
}

impl Lane {
    fn open(folder: &Path, name: &str, sender: Sender, limits: &Limits) -> io::Result<Self> {
        let path = folder.join(format!("{FILES}{name}.jsonl"));
        let mut waiting = VecDeque::new();
        for line in journal::read(&path)? {
            // One that is not whole was being written when the power failed.
            match serde_json::from_str(&line) {
                Ok(Line::Added(parcel)) => waiting.push_back(parcel),
                Ok(Line::Done(id)) => remove(&mut waiting, &id),
                Err(_) => {}
            }
        }
        let waiting = Arc::new(Mutex::new(waiting));
        let known = waiting.clone();
        let contents = Arc::new(move || {
            let parcels = known.lock().clone();
            let lines = parcels.into_iter().map(Line::Added);
            lines
                .filter_map(|line| serde_json::to_string(&line).ok())
                .collect()
        });
        Ok(Self {
            name: name.to_owned(),
            sender,
            waiting,
            journal: Journal::begin(path, "the messages that are to go out", contents)?,
            added: Notify::new(),
            patience: limits.delivery_patience,
            first_pause: limits.first_pause,
        })
    }

    fn write(&self, line: &Line) {
        if let Ok(line) = serde_json::to_string(line) {
            self.journal.add(line);
        }
    }

    fn add(&self, parcel: Parcel) {
        let mut waiting = self.waiting.lock();
        self.write(&Line::Added(parcel.clone()));
        waiting.push_back(parcel);
        let too_many = if waiting.len() > MOST {
            waiting.pop_front()
        } else {
            None
        };
        if let Some(old) = &too_many {
            self.write(&Line::Done(old.message.id.clone()));
        }
        drop(waiting);
        if let Some(old) = too_many {
            self.give_up(&old, &format!("more than {MOST} messages wait"));
        }
        self.added.notify_one();
    }

    /// `parcel` does not wait any more.
    fn done(&self, parcel: &Parcel) {
        let mut waiting = self.waiting.lock();
        remove(&mut waiting, &parcel.message.id);
        self.write(&Line::Done(parcel.message.id.clone()));
        drop(waiting);
    }

    fn give_up(&self, parcel: &Parcel, why: &str) {
        if self.name == IPHONES {
            tracing::error!(
                target: "cave_home_notify",
                "iPhones were not woken for a message: {why} — they show it when they look by \
                 themselves"
            );
        } else {
            tracing::error!(
                target: "cave_home_notify",
                "a message for `{}` was not sent by `{}` and is given up: {why}",
                parcel.message.topic,
                self.name
            );
        }
    }

    /// Send what waits, one after the other, for ever.
    async fn run(self: Arc<Self>) {
        let mut pause = self.first_pause;
        let mut has_failed = false;
        loop {
            let first = self.waiting.lock().front().cloned();
            let Some(parcel) = first else {
                self.added.notified().await;
                continue;
            };
            if parcel.until <= now() {
                self.done(&parcel);
                self.give_up(&parcel, "it has waited for too long");
                continue;
            }
            // A server has its time for all of it together.
            let sent = timeout(2 * self.patience, self.sender.send(&parcel.message)).await;
            let sent = sent.unwrap_or_else(|_| Err(Failure::later("it does not answer")));
            match sent {
                Ok(()) => {
                    self.done(&parcel);
                    pause = self.first_pause;
                    if has_failed {
                        // A warning, although it is none: whoever has read
                        // that there is a problem is to read this too.
                        tracing::warn!(
                            target: "cave_home_notify",
                            "messages by `{}` go out again",
                            self.name
                        );
                    }
                    has_failed = false;
                }
                Err(Failure { why, wait: None }) => {
                    self.done(&parcel);
                    self.give_up(&parcel, &why);
                    pause = self.first_pause;
                }
                Err(Failure {
                    why,
                    wait: Some(wait),
                }) => {
                    if !has_failed {
                        tracing::warn!(
                            target: "cave_home_notify",
                            "messages by `{}` have to wait: {why} — they are kept and tried again",
                            self.name
                        );
                    }
                    has_failed = true;
                    sleep(pause.max(wait).min(LONGEST_PAUSE)).await;
                    pause = LONGEST_PAUSE.min(pause * 2);
                }
            }
        }
    }
}

/// Take the first parcel with the message `id` out of `waiting`.
fn remove(waiting: &mut VecDeque<Parcel>, id: &str) {
    if let Some(at) = waiting.iter().position(|parcel| parcel.message.id == id) {
        waiting.remove(at);
    }
}
