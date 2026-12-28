// SPDX-License-Identifier: Apache-2.0
//! The thread that writes, and the one that keeps order.

use super::attributes::kept;
use super::choice::{AWAY, HOME, PRESENCE};
use super::dating::Dating;
use super::inbox::{Inbox, Report};
use super::{Numbers, Order, is_private, steady, wall};
use crate::store::{Change, Description, History, LAST_RESET, Number, Value, part, split};
use cave_home_groups::units::converted;
use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// How often the files are put in order, in milliseconds.
const TIDY_EVERY: i64 = 60_000;

/// What is known about an entity already.
#[derive(Debug)]
struct Known {
    /// `None` until something was written since the start.
    value: Option<Value>,
    description: Arc<Description>,
    /// The time of the last state.
    at: i64,
}

#[derive(Debug)]
pub struct Writer {
    history: Arc<History>,
    inbox: Arc<Inbox>,
    numbers: Arc<Numbers>,
    dating: Dating,
    known: HashMap<Arc<str>, Known>,
    /// The entities that are nobody's business, as they have said or as one of
    /// their members has. Each stays that until the next start, also if it says
    /// something else meanwhile.
    private: HashSet<Arc<str>>,
    /// What each group is made of.
    groups: HashMap<Arc<str>, Vec<Arc<str>>>,
    /// Nothing since the start is earlier.
    first: i64,
    trouble: Trouble,
}

impl Writer {
    pub fn new(history: Arc<History>, inbox: Arc<Inbox>, numbers: Arc<Numbers>) -> Self {
        let newest = history.known_until();
        Self {
            history,
            inbox,
            numbers,
            dating: Dating::new(newest, wall(), steady()),
            known: HashMap::new(),
            private: HashSet::new(),
            groups: HashMap::new(),
            first: newest + 1,
            trouble: Trouble::default(),
        }
    }

    /// Write until somebody says stop, or nobody can say it any more.
    pub fn run(mut self, orders: &Receiver<Order>, every: Duration) {
        let (to_tidier, tidier) = start_tidier(&self.history);
        let mut last_order = steady() - TIDY_EVERY;
        let mut said = 0;
        let stop = loop {
            let order = orders.recv_timeout(every);
            let saved = self.write();
            self.trouble.hear(&saved);
            match order {
                Ok(Order::Stop(answer)) => break Some(answer),
                Ok(Order::Move(from, to, answer)) => {
                    // Nobody waits for it any more if that fails.
                    drop(answer.send(self.move_history(&from, to.as_deref())));
                }
                Err(RecvTimeoutError::Disconnected) => break None,
                Err(RecvTimeoutError::Timeout) => {}
            }
            let now = steady();
            if now - last_order >= TIDY_EVERY {
                last_order = now;
                // If it is still at it, it will be told the next time.
                let _ = to_tidier.try_send((self.dating.date(now), self.dating.may_expire(now)));
                said = self.say_lost(said);
            }
        };
        self.history
            .break_off(self.dating.date(steady()).max(self.last() + 1));
        let saved = self.history.save();
        self.say_lost(said);
        drop(to_tidier);
        if let Some(tidier) = tidier {
            let _ = tidier.join();
        }
        // What was taken out since the last time. If the files cannot be written
        // now, the next start goes on with that: the log has it, as it has what
        // happened last.
        let finished = self.history.finish();
        if finished.is_err() {
            self.trouble.hear(&finished);
        }
        // Whoever hears that it has stopped may start another one at once.
        drop(self);
        match (stop, saved) {
            // Nobody waits for it any more if that fails.
            (Some(stop), saved) => drop(stop.send(saved)),
            (None, Err(error)) => tracing::error!(
                target: "cave_home_history",
                "what happened last in your home is not in its history ({error})"
            ),
            (None, Ok(())) => {}
        }
    }

    /// The states of before the start were the states up to the last thing
    /// that happened then.
    ///
    /// What an earlier program has written down although it is private goes.
    pub fn begin(&mut self) {
        // Who was in a group is not written down, but what it said.
        let is_group = |id: &str| id.starts_with("group.");
        let mut private = self.history.have_been(AWAY, |_| true);
        private.extend(self.history.have_been(HOME, is_group));
        for entity in self.history.entities() {
            let class = entity.description.device_class.as_deref();
            if is_private(&entity.entity_id) || class == Some(PRESENCE) {
                private.insert(entity.entity_id);
            }
        }
        for id in private {
            self.history.take_out(&id);
        }
        self.trouble.hear(&self.history.finish());
        for entity in self.history.entities() {
            let known = Known {
                value: None,
                description: entity.description,
                at: self.first,
            };
            self.known.insert(entity.entity_id, known);
        }
        self.history.break_off(self.first);
        self.trouble.hear(&self.history.begin());
    }

    /// Have the history of `from` go on under `to`, or take it out.
    pub fn move_history(&mut self, from: &str, to: Option<&str>) -> io::Result<()> {
        for (id, known) in std::mem::take(&mut self.known) {
            let (entity, name) = split(&id);
            if entity != from {
                // What was known of the earlier one with that id is not of
                // this one.
                self.known.entry(id).or_insert(known);
            } else if let Some(to) = to {
                let id = name.map_or_else(|| to.to_owned(), |name| part(to, name));
                self.known.insert(id.into(), known);
            }
        }
        match to {
            Some(to) => self.history.rename(from, to),
            None => self.history.remove(from),
        }
    }

    /// The time of the last state.
    fn last(&self) -> i64 {
        let times = self.known.values().map(|known| known.at);
        times.max().unwrap_or(0)
    }

    /// Write down what has come since the last time.
    pub fn write(&mut self) -> io::Result<()> {
        if let Some(by) = self.dating.look(wall(), steady()) {
            self.history.shift(by);
            for known in self
                .known
                .values_mut()
                .filter(|known| known.value.is_some())
            {
                known.at += by;
            }
            tracing::info!(
                target: "cave_home_history",
                "the clock of this computer was set: the history of your home since the start \
                 goes by it now"
            );
        }
        let reports = self.inbox.take();
        let mut changes: Vec<Change> = Vec::new();
        for report in reports {
            for id in self.now_private(&report) {
                // Nobody knew that before: all of it goes. Many may say it at
                // once, and the tidier writes the files anew for all of them.
                changes.retain(|change| split(&change.entity_id).0 != &*id);
                self.known.retain(|known, _| split(known).0 != &*id);
                self.history.take_out(&id);
            }
            if report.is_wanted && !self.private.contains(&report.entity_id) {
                changes.extend(self.changes(report));
            }
        }
        let lost = self.history.record(&changes);
        let recorded = changes.len() - lost;
        self.numbers
            .recorded
            .fetch_add(recorded as u64, Ordering::Relaxed);
        self.numbers.lost.fetch_add(lost as u64, Ordering::Relaxed);
        self.history.know_until(self.dating.date(steady()));
        self.history.save()
    }

    /// What nobody knew to be private before `report`: the entity itself, and
    /// every group that it is in, also through others.
    fn now_private(&mut self, report: &Report) -> Vec<Arc<str>> {
        let id = &report.entity_id;
        if self.private.contains(id) {
            return Vec::new();
        }
        if !report.members.is_empty() {
            self.groups.insert(id.clone(), report.members.clone());
        }
        let is_one = |member: &Arc<str>| is_private(member) || self.private.contains(member);
        if !report.is_private && !report.members.iter().any(is_one) {
            return Vec::new();
        }
        let mut new = vec![id.clone()];
        let mut next = 0;
        while let Some(member) = new.get(next).cloned() {
            next += 1;
            let groups = self.groups.iter();
            let groups = groups.filter(|(_, members)| members.contains(&member));
            for (group, _) in groups {
                if !self.private.contains(group) && !new.contains(group) {
                    new.push(group.clone());
                }
            }
        }
        self.private.extend(new.iter().cloned());
        new
    }

    /// What `report` changes about the entity and its attributes.
    fn changes(&mut self, mut report: Report) -> Vec<Change> {
        let parts = std::mem::take(&mut report.parts);
        let (id, steady) = (report.entity_id.clone(), report.steady);
        let name = report.description.name.clone();
        let mut changes: Vec<Change> = self.change(report).into_iter().collect();
        // Not before the state it came with, which may have been moved on.
        let at = self.dating.date(steady);
        let at = changes.first().map_or(at, |change| change.at);
        for (part_name, unit) in kept(&id) {
            let told = parts.iter().find(|(name, _)| *name == part_name);
            let value = told.map_or(Value::Nothing, |(_, value)| value.clone());
            let part_id: Arc<str> = part(&id, part_name).into();
            let known = self.known.get(&part_id);
            let was_there = known.is_some_and(|known| {
                let is_known = |value: &Value| *value != Value::Nothing;
                known.value.as_ref().is_some_and(is_known)
            });
            if value == Value::Nothing && (!was_there || part_name == LAST_RESET) {
                continue;
            }
            let description = Arc::new(Description {
                name: name.clone().or_else(|| known?.description.name.clone()),
                unit: unit.map(Arc::from),
                ..Description::default()
            });
            changes.extend(self.told(part_id, at, value, description));
        }
        changes
    }

    /// What `report` changes, `None` if the state is the same.
    fn change(&mut self, report: Report) -> Option<Change> {
        if report.state.is_none() && !self.known.contains_key(&report.entity_id) {
            // It has left the home, and there is no history that could end.
            return None;
        }
        let at = self.dating.date(report.steady);
        let Report {
            entity_id,
            state,
            mut description,
            ..
        } = report;
        let says_nothing = matches!(state.as_deref(), None | Some("unavailable" | "unknown"));
        if let Some(known) = self.known.get(&entity_id).filter(|_| says_nothing) {
            // It has no unit then, and will have the same one again.
            let mut same = (*known.description).clone();
            if description.name.is_some() {
                same.name.clone_from(&description.name);
            }
            description = Arc::new(same);
        }
        let value = state.map_or(Value::Nothing, |state| {
            value(&entity_id, state, &description)
        });
        self.told(entity_id, at, value, description)
    }

    /// A number in the unit in which the entity has its history already, if it
    /// has changed to another one of the same kind: kilowatt hours that go on
    /// from watt hours. The recorder of Home Assistant does it for its averages
    /// (`_normalize_states`, `components/sensor/recorder.py`).
    fn in_its_unit(
        &self,
        entity_id: &str,
        value: Value,
        description: Arc<Description>,
    ) -> (Value, Arc<Description>) {
        let known = self.known.get(entity_id).map(|known| &known.description);
        let units =
            known.and_then(|known| Some((description.unit.as_ref()?, known.unit.as_ref()?)));
        let (Some((from, to)), Value::Number(number)) = (units, &value) else {
            return (value, description);
        };
        if from == to {
            return (value, description);
        }
        let class = description.device_class.as_deref();
        let Some(number) = converted(number.value(), class, from, to) else {
            return (value, description);
        };
        // Without what only the arithmetic has added.
        let text = format!("{number:.8}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        let value = Number::parse(text).map_or(value, Value::Number);
        let unit = Some(to.clone());
        let description = Description {
            unit,
            ..(*description).clone()
        };
        (value, Arc::new(description))
    }

    /// The change to `value` at the time `at`, `None` if it is that already.
    fn told(
        &mut self,
        entity_id: Arc<str>,
        at: i64,
        value: Value,
        description: Arc<Description>,
    ) -> Option<Change> {
        let (value, description) = self.in_its_unit(&entity_id, value, description);
        let is_new = !self.known.contains_key(&entity_id);
        let known = self
            .known
            .entry(entity_id.clone())
            .or_insert_with(|| Known {
                value: None,
                description: description.clone(),
                at: self.first,
            });
        let is_described = !is_new && known.description == description;
        known.description = description.clone();
        // In the order in which it happened, whatever the clock does.
        let at = at.max(known.at + 1);
        if known.value.as_ref() == Some(&value) {
            if !is_described {
                self.history.describe(&entity_id, at, &description);
            }
            return None;
        }
        (known.value, known.at) = (Some(value.clone()), at);
        Some(Change {
            entity_id,
            at,
            value,
            description: (!is_described).then_some(description),
        })
    }

    /// Say how many changes were lost, if there are more than `said`.
    fn say_lost(&self, said: u64) -> u64 {
        let lost = self.numbers.lost.load(Ordering::Relaxed) + self.inbox.lost();
        if lost > said {
            tracing::warn!(
                target: "cave_home_history",
                "{} changes in your home are missing in its history: too much happened at once, \
                 or there was no room for it",
                lost - said
            );
        }
        lost
    }
}

/// What the entity said: a number where a number is meant. The choice `1` of
/// a list is none.
pub fn value(entity_id: &str, state: Arc<str>, description: &Description) -> Value {
    let kind = entity_id.split('.').next().unwrap_or(entity_id);
    let number = if description.unit.is_some() || description.state_class.is_some() {
        Number::measured(&state)
    } else if matches!(kind, "sensor" | "number" | "input_number" | "counter") {
        // It may be a telephone number.
        Number::parse(&state)
    } else {
        None
    };
    number.map_or(Value::Word(state), Value::Number)
}

/// The time of the home, and whether something may go because of its age.
type Tidying = (i64, bool);

/// The thread that keeps the files in order, so that the writing does not
/// wait for that. Without it nothing is lost, but the files get many.
fn start_tidier(history: &Arc<History>) -> (SyncSender<Tidying>, Option<JoinHandle<()>>) {
    let (sender, orders) = sync_channel::<Tidying>(1);
    let history = history.clone();
    let tidy = move || {
        let mut trouble = Trouble::default();
        while let Ok((now, may_expire)) = orders.recv() {
            trouble.hear(&history.tidy(now, may_expire));
        }
    };
    let thread = thread::Builder::new().name("history-files".to_owned());
    let tidier = thread.spawn(tidy);
    if let Err(error) = &tidier {
        tracing::warn!(
            target: "cave_home_history",
            "the history of your home cannot be put in order until the next start ({error})"
        );
    }
    (sender, tidier.ok())
}

fn is_full(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded
    )
}

/// Says once that the disk does not take something, and once that it does
/// again.
#[derive(Debug, Default)]
struct Trouble(bool);

impl Trouble {
    fn hear(&mut self, result: &io::Result<()>) {
        match result {
            Ok(()) if self.0 => tracing::info!(
                target: "cave_home_history",
                "the history of your home goes on"
            ),
            Err(error) if !self.0 && is_full(error) => tracing::warn!(
                target: "cave_home_history",
                "there is no room left for the history of your home: it goes on as soon as there \
                 is, and the rest of your home does not need it"
            ),
            Err(error) if !self.0 => tracing::warn!(
                target: "cave_home_history",
                "the history of your home cannot be written at the moment ({error}): it is tried \
                 again"
            ),
            _ => {}
        }
        self.0 = result.is_err();
    }
}
