// SPDX-License-Identifier: Apache-2.0
//! Heat pumps that a bridge brings to the broker of the home.
//!
//! The bridge says a value on a topic, and a command goes out on another one.
//! That a command has been carried out is known when the bridge says the new
//! value: it is asked for it at once, where the table says how.

use super::entities::{About, one_line};
use super::orders::{NotDone, Order};
use super::point::{Reading, Readings, Value};
use super::pump::{Place, Pump, Write};
use super::table::{Ask, Table, at};
use super::{LOG, Pace, until};
use cave_home_hub::Refused;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, LocalClient, LocalClientError, Message, Publisher};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

/// No message of a bridge that is of use is longer.
const LONGEST: usize = 64 * 1024;

/// How often a value is asked for that the heat pump does not seem to have,
/// and how long it is left alone then.
const TRIES: u8 = 3;
const LEFT_ALONE: Duration = Duration::from_secs(60 * 60);

/// What a topic says.
#[derive(Clone, Copy)]
enum Says {
    /// The value of this entry, or a message with it in it.
    Value(usize),
    /// The field of this entry alone.
    Field(usize),
    /// Whether the sensor of this entry is all right.
    Health(usize),
    Online,
    Trouble,
}

/// What has been said for one entry.
#[derive(Clone, Default)]
struct Heard {
    is_there: bool,
    value: Option<Value>,
    is_broken: bool,
}

struct Question {
    ask: Ask,
    next: Instant,
    /// How often it was asked without an answer.
    tries: u8,
}

/// A command that has gone out and is not known to be done.
struct Out {
    write: Write,
    entry: usize,
    until: Instant,
    /// When to ask again whether it is done.
    ask: Instant,
}

struct Device {
    table: Table,
    pump: Pump,
    pace: Pace,
    heard: Vec<Heard>,
    /// What the bridge says about itself, if it does.
    is_online: Option<bool>,
    last: Option<Instant>,
    questions: Vec<Question>,
    out: Option<Out>,
    /// Whether the log says that it is away.
    is_said_away: bool,
    since: Instant,
}

pub struct Bridge {
    client: LocalClient,
    devices: Vec<Device>,
    topics: BTreeMap<String, Vec<(usize, Says)>>,
}

impl Bridge {
    pub async fn listen(
        client: LocalClient,
        tables: Vec<Table>,
        place: &Place,
    ) -> Result<Self, LocalClientError> {
        let mut topics: BTreeMap<String, Vec<(usize, Says)>> = BTreeMap::new();
        let mut listen = |topic: String, device: usize, says: Says| {
            topics.entry(topic).or_default().push((device, says));
        };
        for (device, table) in tables.iter().enumerate() {
            for (place, entry) in table.values.iter().enumerate() {
                let below = |field: &str| format!("{}/{}", entry.topic, field.replace('.', "/"));
                listen(entry.topic.clone(), device, Says::Value(place));
                if let Some(field) = entry.field.as_deref().filter(|field| !field.contains('*')) {
                    listen(below(field), device, Says::Field(place));
                }
                if let Some(healthy) = &entry.healthy {
                    listen(below(&healthy.field), device, Says::Health(place));
                }
            }
            if let Some(online) = &table.online {
                listen(online.topic.clone(), device, Says::Online);
            }
            if let Some(trouble) = &table.trouble {
                listen(trouble.clone(), device, Says::Trouble);
            }
        }
        for topic in topics.keys() {
            client.subscribe(topic).await?;
        }
        let devices = tables.into_iter().map(|table| Device::new(table, place));
        Ok(Self {
            client,
            devices: devices.collect(),
            topics,
        })
    }

    /// Everything the heat pumps and the home want of each other, until it is
    /// stopped, or the broker or the home has ended.
    pub async fn run(mut self, mut orders: mpsc::Receiver<Order>, mut stop: watch::Receiver<()>) {
        let publisher = self.client.publisher();
        loop {
            let next = self.devices.iter().filter_map(Device::next_moment).min();
            // In this order: what somebody wants does not wait behind
            // everything the bridge has to say.
            tokio::select! {
                biased;
                _ = stop.changed() => break,
                Some(order) = orders.recv() => {
                    let mut devices = self.devices.iter_mut();
                    let device = devices.find(|device| device.table.id == order.device);
                    if let Some(device) = device {
                        device.pump.take(order, Instant::now());
                    }
                }
                () = until(next) => {}
                message = self.client.next() => {
                    let Some(message) = message else { break };
                    if message.missed > 0 {
                        self.catch_up().await;
                    }
                    if self.hear(&message).is_err() {
                        break;
                    }
                }
            }
            let mut has_stopped = false;
            for device in &mut self.devices {
                has_stopped |= device.go_on(&publisher).await.is_err();
            }
            if has_stopped {
                break;
            }
        }
        for device in &mut self.devices {
            // The home may have stopped already.
            let _ = device.pump.is_away(&NotDone::Ended);
        }
    }

    /// Messages got lost: hear what the broker has kept, and ask for the rest.
    async fn catch_up(&mut self) {
        for topic in self.topics.keys() {
            // It fails if the broker has ended. The next message says so too.
            let _ = self.client.subscribe(topic).await;
        }
        for device in &mut self.devices {
            device.ask_for_everything();
        }
    }

    fn hear(&mut self, message: &Message) -> Result<(), Refused> {
        if message.payload.len() > LONGEST {
            return Ok(());
        }
        let Ok(said) = std::str::from_utf8(&message.payload) else {
            return Ok(());
        };
        let mut told = Vec::new();
        for (place, says) in self.topics.get(&message.topic).into_iter().flatten() {
            if let Some(device) = self.devices.get_mut(*place) {
                if device.hear(*says, said, message.retained) && !told.contains(place) {
                    told.push(*place);
                }
            }
        }
        for place in told {
            if let Some(device) = self.devices.get_mut(place) {
                device.tell()?;
            }
        }
        Ok(())
    }
}

impl Device {
    fn new(table: Table, place: &Place) -> Self {
        let about = About {
            key: table.id.clone(),
            name: one_line(&table.name),
            maker: table.maker.as_deref().map(one_line),
            model: table.model.as_deref().map(one_line),
            serial: None,
        };
        let now = Instant::now();
        let mut questions: Vec<Question> = Vec::new();
        for ask in table.values.iter().filter_map(|entry| entry.ask.as_ref()) {
            let known = questions
                .iter_mut()
                .find(|known| (&known.ask.topic, &known.ask.payload) == (&ask.topic, &ask.payload));
            if let Some(known) = known {
                known.ask.every = known.ask.every.min(ask.every);
            } else {
                questions.push(Question {
                    ask: ask.clone(),
                    next: now,
                    tries: 0,
                });
            }
        }
        Self {
            heard: vec![Heard::default(); table.values.len()],
            pump: Pump::new(about, place.clone()),
            pace: place.pace,
            table,
            is_online: None,
            last: None,
            questions,
            out: None,
            is_said_away: false,
            since: now,
        }
    }

    fn silence(&self) -> Duration {
        Duration::from_secs(u64::from(self.table.silence_minutes.max(1)) * 60)
    }

    fn ask_for_everything(&mut self) {
        for question in &mut self.questions {
            question.next = Instant::now();
            question.tries = 0;
        }
    }

    /// Take in what the bridge says. Returns whether it is about a value.
    fn hear(&mut self, says: Says, said: &str, is_old: bool) -> bool {
        let entry = match says {
            Says::Online => {
                self.hear_whether_it_is_there(said);
                return false;
            }
            Says::Trouble => {
                // What it says is not for the household, and an old message is
                // about something else.
                if self.out.is_some() && !is_old {
                    self.is_done(&Err(NotDone::NotTaken));
                }
                return false;
            }
            Says::Value(entry) | Says::Field(entry) | Says::Health(entry) => entry,
        };
        let Some((known, heard)) = self.table.values.get(entry).zip(self.heard.get_mut(entry))
        else {
            return false;
        };
        match says {
            Says::Health(_) => {
                heard.is_broken = known
                    .healthy
                    .as_ref()
                    .is_some_and(|healthy| !said.trim().eq_ignore_ascii_case(&healthy.says));
                return heard.is_there;
            }
            Says::Field(_) => heard.value = known.read(said),
            _ => {
                let json: Option<serde_json::Value> = serde_json::from_str(said).ok();
                if let Some(field) = &known.field {
                    let found = json.as_ref().and_then(|json| at(json, field));
                    // Not a message with the field in it: one of the others on
                    // this topic, or the bridge says each field by itself.
                    let Some(found) = found else { return false };
                    heard.value = known.read(&found);
                    if let Some(healthy) = &known.healthy {
                        let says = json.as_ref().and_then(|json| at(json, &healthy.field));
                        heard.is_broken = says.is_some_and(|says| says != healthy.says);
                    }
                } else {
                    let word = json.as_ref().and_then(serde_json::Value::as_str);
                    heard.value = known.read(word.unwrap_or(said));
                }
            }
        }
        heard.is_there = true;
        let now = Instant::now();
        self.last = Some(now);
        let ask = known.ask.as_ref();
        for question in &mut self.questions {
            if ask.is_some_and(|ask| {
                (&ask.topic, &ask.payload) == (&question.ask.topic, &question.ask.payload)
            }) {
                question.tries = 0;
                question.next = now + Duration::from_secs(u64::from(question.ask.every.max(1)));
            }
        }
        let is_done = self.out.as_ref().is_some_and(|out| {
            let value = self
                .heard
                .get(out.entry)
                .and_then(|heard| heard.value.as_ref());
            out.entry == entry && value.is_some_and(|now| now.is_as_good_as(&out.write.value))
        });
        if is_done && !is_old {
            self.is_done(&Ok(()));
        }
        true
    }

    fn hear_whether_it_is_there(&mut self, said: &str) {
        let online = self.table.online.as_ref();
        let is_online = online.is_some_and(|online| said.trim() == online.yes);
        if is_online {
            if self.is_online != Some(true) {
                self.since = Instant::now();
            }
            // It has connected, perhaps once more.
            self.ask_for_everything();
        } else {
            // What it said before says nothing about how it is when it is back.
            self.heard.fill(Heard::default());
            self.last = None;
        }
        self.is_online = Some(is_online);
    }

    fn is_done(&mut self, answer: &Result<(), NotDone>) {
        self.out = None;
        self.pump.written(answer);
    }

    /// Tell the home what is known now.
    fn tell(&mut self) -> Result<(), Refused> {
        if self.is_online == Some(false) {
            return Ok(());
        }
        self.is_said_away = false;
        let mut readings = Readings::new();
        for (entry, heard) in self.table.values.iter().zip(&self.heard) {
            if heard.is_there {
                let reading = Reading {
                    value: heard.value.clone().filter(|_| !heard.is_broken),
                    takes: entry.takes(),
                };
                readings.insert(entry.point(), reading);
            }
        }
        self.pump.learn(readings)
    }

    /// Do what is due.
    async fn go_on(&mut self, publisher: &Publisher) -> Result<(), Refused> {
        let now = Instant::now();
        self.see_whether_it_is_away(now)?;
        self.pump.mind_the_way_back();
        if let Some(write) = self.pump.next_write(now) {
            self.send(publisher, write, now).await;
        }
        if self.out.as_ref().is_some_and(|out| out.until <= now) {
            self.is_done(&Err(NotDone::NotTaken));
        }
        if let Some(out) = self.out.as_mut().filter(|out| out.ask <= now) {
            out.ask = now + self.pace.ask_again;
            let entry = self.table.values.get(out.entry);
            if let Some(ask) = entry.and_then(|entry| entry.ask.as_ref()) {
                say(publisher, ask).await;
            }
        }
        if self.is_online != Some(false) {
            self.ask(publisher, now).await;
        }
        // The time of the extra heat may be over.
        self.pump.show()
    }

    fn see_whether_it_is_away(&mut self, now: Instant) -> Result<(), Refused> {
        let last = self.last.unwrap_or(self.since);
        let is_silent = now.duration_since(last) >= self.silence();
        let is_away = self.is_online == Some(false) || is_silent;
        if !is_away {
            return Ok(());
        }
        if self.out.is_some() {
            self.is_done(&Err(NotDone::Away));
        }
        if self.pump.is_there() {
            self.heard.fill(Heard::default());
            self.pump.is_away(&NotDone::Away)?;
        }
        if !self.is_said_away {
            self.is_said_away = true;
            tracing::warn!(
                target: LOG,
                "{} does not say anything — check that it is on, and that the box between it and \
                 your home has power",
                self.pump.about.name
            );
        }
        Ok(())
    }

    async fn send(&mut self, publisher: &Publisher, write: Write, now: Instant) {
        let mut entries = self.table.values.iter().enumerate();
        let entry = entries.find(|(_, entry)| entry.point() == write.point);
        let message = entry.and_then(|(_, entry)| entry.message(&write.value));
        let Some(((place, entry), (topic, payload))) = entry.zip(message) else {
            self.pump.written(&Err(NotDone::CannotDoThat));
            return;
        };
        let can_be_asked = entry.ask.is_some();
        match publisher.publish(&topic, payload, QoS::AtLeastOnce).await {
            Ok(Accepted::ForSubscribers) => {}
            Ok(Accepted::NoSubscribers) => return self.pump.written(&Err(NotDone::Away)),
            Err(_) => return self.pump.written(&Err(NotDone::Ended)),
        }
        if can_be_asked {
            self.out = Some(Out {
                write,
                entry: place,
                until: now + self.pace.answer,
                ask: now,
            });
        } else {
            // It says so by itself, or never.
            self.pump.written(&Ok(()));
        }
    }

    async fn ask(&mut self, publisher: &Publisher, now: Instant) {
        let is_there = self.pump.is_there();
        for question in self.questions.iter_mut().filter(|one| one.next <= now) {
            if question.tries >= TRIES && is_there {
                question.tries = 0;
                question.next = now + LEFT_ALONE;
                continue;
            }
            question.tries = question.tries.saturating_add(1);
            question.next = now + Duration::from_secs(u64::from(question.ask.every.max(1)));
            say(publisher, &question.ask).await;
        }
    }

    fn next_moment(&self) -> Option<Instant> {
        let out = self.out.as_ref().map(|out| out.until.min(out.ask));
        let questions = self.questions.iter().map(|question| question.next);
        let next = questions.min().filter(|_| self.is_online != Some(false));
        let silent = self.last.unwrap_or(self.since) + self.silence();
        let silent = (!self.is_said_away).then_some(silent);
        let all = [out, next, silent, self.pump.next_moment()];
        all.into_iter().flatten().min()
    }
}

/// At `QoS` 0: it is asked again if it gets lost, and the broker need not keep
/// it for a bridge that is away.
async fn say(publisher: &Publisher, ask: &Ask) {
    let _ = publisher
        .publish(&ask.topic, ask.payload.clone(), QoS::AtMostOnce)
        .await;
}
