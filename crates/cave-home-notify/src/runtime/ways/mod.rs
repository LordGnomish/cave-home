// SPDX-License-Identifier: Apache-2.0
//! Other ways out of the home: another server for the ntfy app, a web
//! address, e-mail, and the server that wakes iPhones.
//!
//! What goes out waits in a file of its own for each way, so that nothing is
//! lost while the internet is away or the hub starts again, and so that one
//! server that does not answer holds up no other. The messages of one way go
//! out one after the other, in their order while the server cannot be reached.
//! One that the server has trouble with goes behind the others, and is tried
//! again after pauses of its own. If a newer one has taken its place meanwhile it
//! does not go out any more, and neither does one that was taken back. A message
//! that was on its way when the hub was stopped goes out again: it may arrive
//! twice, and does not get lost.

mod send;

use super::accounts::sha256;
use super::journal::{self, Journal};
use super::limits::Limits;
use super::message::{Event, Message};
use super::post::Audience;
use super::settings::{Person, Settings};
use super::{KEPT_FOR, now, server};
use crate::{Channel, Notification, Priority, Subscriber, Topic, route};
use parking_lot::Mutex;
use send::{Failure, Sender, Then};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, sleep_until};

/// The names of the files with what waits begin with this.
const FILES: &str = "notifications-outbox-";

/// What the way to the server for iPhones is called: no other way can have
/// this name.
const IPHONES: &str = "upstream-base-url";

/// How many messages wait for one way. When there are more, one that the server
/// has had trouble with is given up, and the oldest if there is none.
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
    /// How often the server has had trouble with it. If it has, the others go
    /// first.
    #[serde(skip)]
    tries: u32,
    /// When it is tried again.
    #[serde(skip)]
    not_before: Option<Instant>,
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
    /// The messages for several people that have come last. Each is there once.
    shared: Mutex<VecDeque<u64>>,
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

    /// Send `message` on its ways. It waits for nothing. A way that
    /// several people of the same `audience` take has it once, as that of the first.
    pub fn take(&self, message: &Arc<Message>, audience: Audience) {
        if matches!(message.event, Event::MessageClear | Event::MessageDelete) {
            for lane in self.lanes.iter().filter(|lane| lane.sender.replaces()) {
                lane.taken_back(&message.topic, message.sequence());
            }
        }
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
        let recipients = match audience {
            Audience::PhoneOnly => Vec::new(),
            Audience::One | Audience::Several(_) => plan.recipients(),
        };
        for name in recipients {
            let lane = self.lanes.iter().find(|lane| lane.name == name);
            if let Some(lane) = lane.filter(|lane| lane.is_new(audience)) {
                lane.add(Parcel {
                    until: now() + KEPT_FOR,
                    message: Arc::new(self.for_others(message)),
                    tries: 0,
                    not_before: None,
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
                tries: 0,
                not_before: None,
            });
        }
    }

    /// `message` without the buttons that answer: whoever has one of those
    /// can press it, and other servers are not to. A picture of the home stays there
    /// as well.
    fn for_others(&self, message: &Message) -> Message {
        let answer = format!("{}{}", self.address, server::ANSWER_PATH);
        let mut message = message.clone();
        message.actions.retain(|action| action.url != answer);
        message.forget_picture();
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
                // It can be there twice, when it came while the file was
                // written anew.
                Ok(Line::Added(parcel)) if has(&waiting, &parcel) => {}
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
            shared: Mutex::default(),

            first_pause: limits.first_pause,
        })
    }

    fn write(&self, line: &Line) {
        if let Ok(line) = serde_json::to_string(line) {
            self.journal.add(line);
        }
    }

    /// Whether nothing for the same `audience` of several people has come yet.
    fn is_new(&self, audience: Audience) -> bool {
        const LAST: usize = 100;
        let Audience::Several(number) = audience else {
            return true;
        };
        let mut last = self.shared.lock();
        if last.contains(&number) {
            return false;
        }
        last.push_back(number);
        if last.len() > LAST {
            last.pop_front();
        }
        true
    }

    fn add(&self, parcel: Parcel) {
        let mut waiting = self.waiting.lock();
        self.write(&Line::Added(parcel.clone()));
        waiting.push_back(parcel);
        // One the server does not take goes before one it has not seen.
        let too_many = if waiting.len() > MOST {
            let hard = waiting.iter().position(|parcel| parcel.tries > 0);
            waiting.remove(hard.unwrap_or(0))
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

    /// The server has taken `parcel`: what came before it and has the same name
    /// would take its place, and does not go out any more.
    fn replaced(&self, parcel: &Parcel) {
        let mut waiting = self.waiting.lock();
        let (id, name) = (&parcel.message.id, parcel.message.sequence());
        let at = waiting.iter().position(|it| it.message.id == *id);
        let older = waiting.iter().take(at.unwrap_or(0));
        let older = older.filter(|it| it.message.sequence() == name);
        let older = older.map(|it| it.message.id.clone()).collect();
        self.leave_out(&mut waiting, older);
        drop(waiting);
    }

    /// The home has taken back what is called `name` on `topic`: there it would
    /// stay, so it does not go out any more.
    fn taken_back(&self, topic: &str, name: &str) {
        let mut waiting = self.waiting.lock();
        let gone = waiting.iter().map(|it| &it.message);
        let gone = gone.filter(|it| it.topic == topic && it.sequence() == name);
        let gone = gone.map(|it| it.id.clone()).collect();
        self.leave_out(&mut waiting, gone);
        drop(waiting);
    }

    fn leave_out(&self, waiting: &mut VecDeque<Parcel>, ids: Vec<String>) {
        for id in ids {
            remove(waiting, &id);
            self.write(&Line::Done(id));
        }
    }

    /// Wait until there is one that the server has not seen yet. For the first try
    /// with a message that makes no difference: it has the usual time only.
    async fn others_come(&self) {
        while !self.waiting.lock().iter().any(|it| it.tries == 0) {
            self.added.notified().await;
        }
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
                "a message for `{}` was not sent by `{}` and is given up: {why} — check \
                 it in `notifications.yaml`",
                parcel.message.topic,
                self.name
            );
        }
    }

    /// The next one to be sent: the first that is new, or else the one that has
    /// waited for its next try for longest.
    fn next(&self, now: Instant) -> Next {
        let waiting = self.waiting.lock();
        let new = waiting.iter().find(|parcel| parcel.tries == 0);
        let next = new.or_else(|| waiting.iter().min_by_key(|parcel| parcel.not_before));
        let next = next.cloned();
        drop(waiting);
        let Some(parcel) = next else {
            return Next::Nothing;
        };
        match parcel.not_before {
            Some(time) if time > now => Next::NotBefore(time),
            _ => Next::Send(parcel),
        }
    }

    /// The server has had trouble with `parcel`: it has to wait, and the others
    /// go first.
    fn put_behind(&self, parcel: &Parcel, now: Instant) {
        let mut waiting = self.waiting.lock();
        let id = &parcel.message.id;
        // It may have been given up meanwhile because there are too many.
        if let Some(parcel) = waiting.iter_mut().find(|it| it.message.id == *id) {
            parcel.not_before = Some(now + pause(self.first_pause, parcel.tries));
            parcel.tries += 1;
        }
    }

    /// Whether the server has trouble with none of those that wait.
    fn is_smooth(&self) -> bool {
        self.waiting.lock().iter().all(|parcel| parcel.tries == 0)
    }

    /// Send what waits, one after the other, for ever.
    async fn run(self: Arc<Self>) {
        // How often in a row nothing was taken.
        let mut in_vain = 0;
        let mut said = Said::default();
        loop {
            let parcel = match self.next(Instant::now()) {
                Next::Send(parcel) => parcel,
                Next::NotBefore(time) => {
                    tokio::select! {
                        () = self.added.notified() => {}
                        () = sleep_until(time) => {}
                    }
                    continue;
                }
                Next::Nothing => {
                    self.added.notified().await;
                    continue;
                }
            };
            if parcel.until <= now() {
                self.done(&parcel);
                self.give_up(&parcel, "it has waited for too long");
                continue;
            }
            let others_come = self.others_come();
            let sent = self.sender.send(&parcel.message, parcel.tries, others_come);
            let Err(Failure { why, then }) = sent.await else {
                in_vain = 0;
                if self.sender.replaces() {
                    self.replaced(&parcel);
                }
                self.done(&parcel);
                said.goes(&self.name, self.is_smooth());
                continue;
            };
            match then {
                Then::GiveUp => {
                    in_vain = 0;
                    self.done(&parcel);
                    self.give_up(&parcel, &why);
                }
                Then::AllWait(asked) => {
                    said.all_wait(&self.name, &why);
                    sleep(waits(pause(self.first_pause, in_vain), asked)).await;
                    in_vain += 1;
                }
                Then::OthersFirst => {
                    in_vain = 0;
                    said.one_waits(&self.name, &why);
                    self.put_behind(&parcel, Instant::now());
                    // One that has trouble with all of them is not to have them
                    // all at once.
                    sleep(self.first_pause).await;
                }
            }
        }
    }
}

/// What a way has to do next.
#[derive(Debug)]
enum Next {
    Send(Parcel),
    /// All that wait have been tried, and none is to be tried before this.
    NotBefore(Instant),
    Nothing,
}

/// What the log has said about a way, and nobody has to read twice. All of it is
/// a warning, also that something works again: whoever has read that there is a
/// problem is to read this too.
#[derive(Debug, Default)]
struct Said {
    /// Why all messages have to wait.
    all_wait: Option<String>,
    /// That a single one has to.
    one_waits: bool,
}

impl Said {
    fn all_wait(&mut self, name: &str, why: &str) {
        if self.all_wait.as_deref() != Some(why) {
            tracing::warn!(
                target: "cave_home_notify",
                "messages by `{name}` have to wait: {why} — they are kept and tried again"
            );
            self.all_wait = Some(why.to_owned());
        }
    }

    fn one_waits(&mut self, name: &str, why: &str) {
        if !self.one_waits {
            tracing::warn!(
                target: "cave_home_notify",
                "a message by `{name}` has to wait: {why} — it is kept and tried again, and the \
                 others go first"
            );
            self.one_waits = true;
        }
    }

    /// A message has gone out. `is_smooth` if there is none any more that a
    /// server has trouble with.
    fn goes(&mut self, name: &str, is_smooth: bool) {
        if self.all_wait.take().is_some() {
            tracing::warn!(target: "cave_home_notify", "messages by `{name}` go out again");
        }
        if is_smooth && std::mem::take(&mut self.one_waits) {
            tracing::warn!(target: "cave_home_notify", "`{name}` takes every message again");
        }
    }
}

/// The pause after a try that comes after `before` others. Each is twice as long
/// as the one before.
fn pause(first: Duration, before: u32) -> Duration {
    let times = 2_u32.saturating_pow(before);
    LONGEST_PAUSE.min(first.saturating_mul(times))
}

/// How long to wait when it is the turn of `pause`, and the server has asked for
/// `asked`.
fn waits(pause: Duration, asked: Duration) -> Duration {
    pause.max(asked).min(LONGEST_PAUSE)
}

fn has(waiting: &VecDeque<Parcel>, parcel: &Parcel) -> bool {
    let id = &parcel.message.id;
    waiting.iter().any(|other| other.message.id == *id)
}

/// Take the first parcel with the message `id` out of `waiting`.
fn remove(waiting: &mut VecDeque<Parcel>, id: &str) {
    if let Some(at) = waiting.iter().position(|parcel| parcel.message.id == id) {
        waiting.remove(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::settings::{Kind, Way};
    use serde_json::json;
    use std::path::PathBuf;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A folder for one test.
    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A lane in which nothing is sent, with the messages `ids` in it.
    fn lane(name: &str, ids: &[String]) -> Result<(Lane, Scratch), Box<dyn std::error::Error>> {
        let folder = format!("cave-home-lane-{}-{name}", std::process::id());
        let scratch = Scratch(std::env::temp_dir().join(folder));
        std::fs::create_dir_all(&scratch.0)?;
        let way = Way {
            name: name.to_owned(),
            kind: Kind::Webhook {
                address: "http://127.0.0.1:9/".to_owned(),
            },
            certificate: None,
            secret: None,
        };
        let limits = Limits::default();
        let sender = Sender::new(&way, limits.delivery_patience)?;
        let lane = Lane::open(&scratch.0, name, sender, &limits)?;
        for id in ids {
            lane.add(parcel(id)?);
        }
        Ok((lane, scratch))
    }

    fn parcel(id: &str) -> serde_json::Result<Parcel> {
        let message = json!({ "id": id, "time": 1, "event": "message", "topic": "ben" });
        serde_json::from_value(json!({ "until": u32::MAX, "message": message }))
    }

    fn next(lane: &Lane, at: Instant) -> Option<String> {
        match lane.next(at) {
            Next::Send(parcel) => Some(parcel.message.id.clone()),
            Next::NotBefore(_) | Next::Nothing => None,
        }
    }

    /// Those a server has trouble with take turns, after all others, and each
    /// has pauses of its own.
    #[tokio::test]
    async fn messages_that_a_server_chokes_on_take_turns() -> TestResult {
        let ids = ["a", "b", "c"].map(str::to_owned);
        let (lane, _scratch) = lane("turns", &ids)?;
        let (began, first) = (Instant::now(), lane.first_pause);
        let mut now = began;
        for expected in ["a", "b", "c"] {
            assert_eq!(next(&lane, now).as_deref(), Some(expected));
            lane.put_behind(&parcel(expected)?, now);
            now += first / 10;
        }
        // They have to wait for their turn, and one that is new has not.
        assert_eq!(next(&lane, now), None);
        assert!(!lane.is_smooth());
        now = began + 2 * first;
        for expected in ["a", "b"] {
            assert_eq!(next(&lane, now).as_deref(), Some(expected));
            lane.put_behind(&parcel(expected)?, now);
        }
        lane.add(parcel("d")?);
        assert_eq!(next(&lane, now).as_deref(), Some("d"));
        lane.done(&parcel("d")?);
        assert_eq!(next(&lane, now).as_deref(), Some("c"));
        lane.done(&parcel("c")?);
        // The second pause is twice as long.
        assert_eq!(next(&lane, now + first), None);
        assert_eq!(next(&lane, now + 2 * first).as_deref(), Some("a"));
        for id in ["a", "b"] {
            lane.done(&parcel(id)?);
        }
        assert!(lane.is_smooth());
        Ok(())
    }

    /// Only what is older and has the same name goes, also in the file.
    #[tokio::test]
    async fn a_newer_message_takes_the_place_of_older_ones() -> TestResult {
        let named = |id: &str, name: &str| {
            let message = json!({
                "id": id, "time": 1, "event": "message", "topic": "ben", "sequence_id": name,
            });
            serde_json::from_value::<Parcel>(json!({ "until": u32::MAX, "message": message }))
        };
        let (lane, scratch) = lane("names", &["a".to_owned()])?;
        for (id, name) in [
            ("b", "door"),
            ("c", "gate"),
            ("d", "door"),
            ("e", "door"),
            ("f", "door"),
        ] {
            lane.add(named(id, name)?);
        }
        lane.replaced(&named("e", "door")?);
        let left = |lane: &Lane| -> Vec<String> {
            let waiting = lane.waiting.lock();
            waiting.iter().map(|it| it.message.id.clone()).collect()
        };
        assert_eq!(left(&lane), ["a", "c", "e", "f"]);
        lane.journal.close();
        let lines = journal::read(&scratch.0.join(format!("{FILES}names.jsonl")))?;
        let done = lines.iter().filter(|line| line.contains("done")).count();
        assert_eq!(done, 2);
        Ok(())
    }

    /// Of the same person, and with the same name.
    #[tokio::test]
    async fn only_what_was_taken_back_goes() -> TestResult {
        let (lane, _scratch) = lane("back", &["a".to_owned()])?;
        for (id, topic, name) in [
            ("b", "ben", "door"),
            ("c", "anna", "door"),
            ("d", "ben", "gate"),
            ("e", "ben", "door"),
        ] {
            let message = json!({
                "id": id, "time": 1, "event": "message", "topic": topic, "sequence_id": name,
            });
            lane.add(serde_json::from_value(
                json!({ "until": u32::MAX, "message": message }),
            )?);
        }
        lane.taken_back("ben", "door");
        let waiting: Vec<String> = {
            let waiting = lane.waiting.lock();
            waiting.iter().map(|it| it.message.id.clone()).collect()
        };
        assert_eq!(waiting, ["a", "c", "d"]);
        Ok(())
    }

    #[test]
    fn a_pause_is_twice_the_last_one() {
        let seconds = Duration::from_secs;
        let pauses = [0, 1, 2, 6, 7, 1000].map(|before| pause(seconds(5), before));
        assert_eq!(pauses, [5, 10, 20, 320, 600, 600].map(seconds));
    }

    /// With too many of them, one that has been tried goes, and else the oldest.
    #[tokio::test]
    async fn one_that_has_been_tried_is_given_up_first() -> TestResult {
        let ids: Vec<String> = (0..MOST).map(|number| number.to_string()).collect();
        let (lane, _scratch) = lane("many", &ids)?;
        lane.put_behind(&parcel("7")?, Instant::now());
        lane.add(parcel("new")?);
        let is_there = |id: &str| lane.waiting.lock().iter().any(|it| it.message.id == id);
        assert!(is_there("0") && !is_there("7") && is_there("new"));
        lane.add(parcel("newer")?);
        assert!(!is_there("0") && is_there("1") && is_there("newer"));
        Ok(())
    }

    /// A server can ask for more time than usual, and not for a day.
    #[test]
    fn a_server_is_given_the_time_it_asks_for() {
        let seconds = Duration::from_secs;
        assert_eq!(waits(seconds(5), seconds(0)), seconds(5));
        assert_eq!(waits(seconds(5), seconds(30)), seconds(30));
        assert_eq!(waits(seconds(40), seconds(30)), seconds(40));
        assert_eq!(waits(seconds(5), seconds(86_400)), seconds(600));
    }
}
