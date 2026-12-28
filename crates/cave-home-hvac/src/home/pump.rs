// SPDX-License-Identifier: Apache-2.0
//! One heat pump: what the home shows of it, and what is on its way to it,
//! whichever way that is.
//!
//! The task that speaks with the device tells it what the device says
//! ([`Pump::learn`]), asks it what to write next ([`Pump::next_write`]) and
//! says what became of that ([`Pump::written`]). Nothing in here waits.

use super::entities::{
    About, Drawer, History, PLATFORM, Shown, Thing, Warmer, remember, warmer, wishes,
};
use super::extra::{self, ExtraHeat, Raised, Record, Records, seconds};
use super::looks::in_language;
use super::orders::{Answer, MoreHeat, NotDone, Order, Way, Wish};
use super::point::{Point, Readings, Value, What, complete, value};
use super::{LOG, MostWrites, Pace};
use crate::Lang;
use cave_home_hub::command::Climate;
use cave_home_hub::{Command, Home, OwnEntity, Refused};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

/// After this a device that has taken something and says something else means
/// that. A maker is asked for it for longer than a minute.
const SETTLED: Duration = Duration::from_secs(3 * 60);

const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// A value the device has taken and may not say yet.
struct Taken {
    value: Value,
    /// What it may still say meanwhile: how it was before that.
    before: Vec<Value>,
    until: Instant,
}

/// One value to be written.
#[derive(Debug, Clone, PartialEq)]
pub struct Write {
    pub point: Point,
    pub value: Value,
}

type Waiting = Vec<oneshot::Sender<Answer>>;

/// Why something is written.
enum For {
    Somebody(Waiting),
    /// More heat, which goes back if not all of it can be done.
    MoreHeat(Waiting),
    /// One value of the way back.
    WayBack(Point),
}

/// Whose share of what it can be told something is of.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Share {
    /// A circuit that is off goes on.
    OnAgain,
    /// One gets warmer.
    MoreDegrees,
    /// The hot water is heated once.
    Once,
    /// Whatever else a person or a rule wants.
    People,
    /// Extra heat, and its way back.
    ExtraHeat,
}

/// Which commands count for a share, and how many of all it can have.
type Rule = (fn(Share) -> bool, fn(u32) -> u32);

struct Job {
    writes: VecDeque<Write>,
    /// Not before this: a finger may still be on the slider.
    from: Instant,
    /// Then in any case.
    at_the_latest: Instant,
    why: For,
}

/// An entity as the home has it.
struct Entry {
    own: OwnEntity,
    shown: Shown,
    /// Whether that has been reported since it is available.
    is_told: bool,
}

/// What a pump needs to know about the home.
#[derive(Clone)]
pub struct Place {
    pub home: Home,
    pub language: Lang,
    pub pace: Pace,
    pub usual: ExtraHeat,
    pub most_writes: MostWrites,
    pub records: Records,
    pub orders: mpsc::Sender<Order>,
}

pub struct Pump {
    pub about: About,
    place: Place,
    /// What it has said last.
    readings: Readings,
    is_there: bool,
    entries: BTreeMap<Thing, Entry>,
    jobs: VecDeque<Job>,
    /// The one of which a write is out.
    current: Option<Job>,
    last_write: Option<Instant>,
    /// What it has taken, until it says so itself.
    taken: BTreeMap<Point, Taken>,
    /// How its circuits were when they were on.
    history: History,
    /// More heat, until everything is as before.
    record: Option<Record>,
    /// Not before this another try of the way back, after one that failed.
    back_from: Option<Instant>,
    back_pause: Duration,
    /// Those who have ended it and want to know that it is so.
    going_back: Waiting,
    /// Since when it is there without a break.
    there_since: Instant,
    /// When it was told something, for a day.
    writes: VecDeque<(Instant, Share)>,
    /// When it was to be told too much last.
    enough: Option<Instant>,
    /// What it was told and has not done, as far as the home knows. It may have
    /// done it all the same, until it says how that is.
    doubtful: BTreeSet<Point>,
    /// What extra heat is to raise and has not raised yet.
    untouched: BTreeSet<Point>,
    /// When to try once more to have `record` in the file, if it is not.
    save_from: Option<Instant>,
}

impl Pump {
    pub fn new(about: About, place: Place) -> Self {
        let record = place.records.of(&about.key);
        let back_pause = place.pace.first_pause;
        Self {
            about,
            place,
            readings: Readings::new(),
            is_there: false,
            entries: BTreeMap::new(),
            jobs: VecDeque::new(),
            current: None,
            last_write: None,
            taken: BTreeMap::new(),
            history: History::new(),
            record,
            back_from: None,
            back_pause,
            going_back: Waiting::new(),
            there_since: Instant::now(),
            writes: VecDeque::new(),
            enough: None,
            doubtful: BTreeSet::new(),
            untouched: BTreeSet::new(),
            save_from: None,
        }
    }

    pub const fn is_there(&self) -> bool {
        self.is_there
    }

    /// What it has said last about `point`.
    pub fn says(&self, point: Point) -> Option<&Value> {
        value(&self.readings, point)
    }

    /// The device has said something about `point` just now.
    pub fn is_said(&mut self, point: Point) {
        self.doubtful.remove(&point);
    }

    /// The device has said something about everything just now.
    pub fn all_is_said(&mut self) {
        self.doubtful.clear();
    }

    /// The device says `readings`, and nothing else.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn learn(&mut self, mut readings: Readings) -> Result<(), Refused> {
        complete(&mut readings);
        self.readings = readings;
        let now = Instant::now();
        let readings = &self.readings;
        self.taken.retain(|point, taken| {
            // Anything else than how it was is news: that it is done, or that
            // somebody has set it at the device.
            let is_old = value(readings, *point).is_none_or(|says| {
                let mut before = taken.before.iter();
                before.any(|before| says.is_as_good_as(before)) && !says.is_as_good_as(&taken.value)
            });
            is_old && now < taken.until
        });
        remember(&mut self.history, &self.readings, now);
        if !std::mem::replace(&mut self.is_there, true) {
            self.there_since = now;
        }
        self.mind_the_way_back();
        self.show()
    }

    /// The device cannot be reached. Whoever wants something of it is told.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn is_away(&mut self, why: &NotDone) -> Result<(), Refused> {
        self.is_there = false;
        // Somebody may set it at the device meanwhile.
        self.taken.clear();
        self.doubtful.clear();
        for job in std::mem::take(&mut self.jobs) {
            self.end(job, &Err(why.clone()));
        }
        self.is_back(&Err(why.clone()));
        let entries = self.entries.values_mut();
        for entry in entries.filter(|entry| entry.is_told) {
            entry.is_told = false;
            unless_stopped(entry.own.set_available(false))?;
        }
        Ok(())
    }

    /// Take an order. It is answered when the device has done it.
    pub fn take(&mut self, order: Order, now: Instant) {
        let Order {
            thing,
            wish,
            answer,
            ..
        } = order;
        if answer.is_closed() {
            return;
        }
        if !self.is_there {
            let _ = answer.send(Err(NotDone::Away));
            return;
        }
        let begun = match (thing, wish) {
            (Thing::ExtraHeat, Wish::MoreHeat(wish)) => self.more_heat(wish, now),
            (Thing::ExtraHeat, Wish::Command(Command::TurnOn(_))) => {
                self.more_heat(MoreHeat::default(), now)
            }
            (Thing::ExtraHeat, Wish::Command(Command::TurnOff(_))) => {
                self.enough_heat(answer);
                return;
            }
            (thing, Wish::Command(command)) => wishes(
                &self.without_doubt(&command),
                &self.history,
                thing,
                &command,
            )
            .map(|wishes| self.job(wishes, now))
            .map_err(NotDone::from),
            (_, Wish::MoreHeat(_)) => Err(NotDone::CannotDoThat),
        };
        match begun {
            Err(why) => {
                let _ = answer.send(Err(why));
            }
            Ok(None) => {
                let _ = answer.send(Ok(()));
            }
            Ok(Some(mut job)) => {
                match &mut job.why {
                    For::Somebody(waiting) | For::MoreHeat(waiting) => waiting.push(answer),
                    For::WayBack(_) => {}
                }
                self.jobs.push_back(job);
            }
        }
    }

    /// The job for what a person or a rule wants, `None` if all is so already.
    /// Of the jobs that wait, it takes the place of those it covers.
    fn job(&mut self, wishes: Vec<(Point, Value)>, now: Instant) -> Option<Job> {
        let is_wished = |point: Point| wishes.iter().any(|(wished, _)| *wished == point);
        let mut waiting = Waiting::new();
        let mut first = now;
        let rest = self.place.pace.rest;
        let longest = self.place.pace.longest_rest;
        self.jobs.retain_mut(|job| {
            let For::Somebody(others) = &mut job.why else {
                return true;
            };
            let is_covered = job.writes.iter().all(|write| is_wished(write.point));
            if is_covered {
                waiting.append(others);
                first = first.min(job.at_the_latest - longest);
            }
            !is_covered
        });
        let is_on_its_way = |point: Point| {
            let jobs = self.jobs.iter().chain(&self.current);
            jobs.flat_map(|job| &job.writes)
                .any(|write| write.point == point)
        };
        let writes: VecDeque<Write> = wishes
            .into_iter()
            .filter(|(point, wanted)| {
                let is_so = self.is_so(*point, wanted);
                !is_so || is_on_its_way(*point)
            })
            .map(|(point, value)| Write { point, value })
            .collect();
        if writes.is_empty() {
            // The slider is back where it was.
            for answer in waiting {
                let _ = answer.send(Ok(()));
            }
            return None;
        }
        let is_a_slider = writes
            .iter()
            .all(|write| matches!(write.value, Value::Number(_)));
        let at_the_latest = first + longest;
        Some(Job {
            writes,
            from: if is_a_slider {
                (now + rest).min(at_the_latest)
            } else {
                now
            },
            at_the_latest,
            why: For::Somebody(waiting),
        })
    }

    /// Whether `point` is `wanted` already, by what the device has taken last or
    /// says.
    fn is_so(&self, point: Point, wanted: &Value) -> bool {
        if self.doubtful.contains(&point) {
            return false;
        }
        let taken = self.taken.get(&point).map(|taken| &taken.value);
        let now = taken.or_else(|| self.says(point));
        now.is_some_and(|now| now.is_as_good_as(wanted))
    }

    /// What the device says, with what it has taken and does not say yet.
    /// Whatever is decided goes by this, and what is shown does not.
    fn as_it_will_be(&self) -> Readings {
        let mut readings = self.readings.clone();
        for (point, taken) in &self.taken {
            if let Some(reading) = readings.get_mut(point) {
                reading.value = Some(taken.value.clone());
            }
        }
        readings
    }

    /// The same for `command`, without what is not known for certain: how a
    /// circuit runs, and in which programme if that is what is wanted.
    fn without_doubt(&self, command: &Command) -> Readings {
        let is_a_preset = matches!(command, Command::Climate(Climate::Preset(_)));
        let mut readings = self.as_it_will_be();
        for point in &self.doubtful {
            let counts = point.what == What::Mode || (point.what == What::Program && is_a_preset);
            if let Some(reading) = readings.get_mut(point).filter(|_| counts) {
                reading.value = None;
            }
        }
        readings
    }

    /// The seconds since 1970, by the clock of the home.
    fn time(&self) -> i64 {
        self.place.home.clock().now().unix_timestamp()
    }

    fn more_heat(&mut self, wish: MoreHeat, now: Instant) -> Result<Option<Job>, NotDone> {
        let usual = self.place.usual;
        let raised = extra::plan(&self.as_it_will_be(), usual, wish, self.record.as_ref())?;
        let usually = Duration::from_secs(u64::from(usual.minutes) * 60);
        let lasts = seconds(wish.lasts.unwrap_or(usually));
        let is_quiet = self.jobs.is_empty() && self.current.is_none();
        // It may say that it is warm still while that is being set back.
        let goes_back = |point: Point| {
            let current = self.current.as_ref();
            current.is_some_and(|job| matches!(job.why, For::WayBack(back) if back == point))
        };
        let missing = raised
            .iter()
            .filter(|raised| goes_back(raised.point) || !self.is_so(raised.point, &raised.to));
        let missing = missing.count();
        self.spare_its_memory(now, missing, Share::ExtraHeat)?;
        let is_new = |point: &Point| {
            let mut before = self.record.iter().flat_map(|record| &record.raised);
            before.all(|before| before.point != *point)
        };
        let points = raised.iter().map(|raised| raised.point);
        let new: Vec<Point> = points.filter(is_new).collect();
        self.save(Some(Record {
            until: self.time().saturating_add(lasts),
            lasts,
            raised: raised.clone(),
        }))
        .map_err(|_| {
            let why = "your home cannot write down how to go back to the usual warmth, so it has \
                       changed nothing";
            NotDone::Unsuitable(why.to_owned())
        })?;
        self.untouched.extend(new);
        // What is on its way back is wanted warm once more. If that is being
        // written just now, it is not the end of the new wish. An earlier wish
        // that waits is in the new one.
        let mut waiting = Waiting::new();
        self.jobs.retain_mut(|job| match &mut job.why {
            For::Somebody(_) => true,
            For::MoreHeat(others) => {
                waiting.append(others);
                false
            }
            For::WayBack(_) => false,
        });
        if let Some(job) = &mut self.current {
            if matches!(job.why, For::WayBack(_)) {
                job.why = For::Somebody(Waiting::new());
            }
        }
        // Nobody waits for the end of what goes on.
        self.is_back(&Ok(()));
        if is_quiet && missing == 0 {
            return Ok(None);
        }
        let writes = raised.into_iter().map(|raised| Write {
            point: raised.point,
            value: raised.to,
        });
        Ok(Some(Job {
            writes: writes.collect(),
            from: now,
            at_the_latest: now,
            why: For::MoreHeat(waiting),
        }))
    }

    /// See whether it can be told `more` things now, of this `share`.
    ///
    /// Extra heat has half of all, so that the sun leaves something for people.
    /// People have what is left but the last tenth: that is for a circuit that
    /// somebody switches on again or makes warmer, and for hot water. Nobody stays in
    /// the cold because it was made colder once too often. Of that tenth the last half
    /// is for a circuit that is off or cold and is not any more, and for water that was
    /// too cold for a shower, however many steps somebody takes to a warmer room.
    /// Hot water once has the first half, and extra heat counts for that.
    ///
    /// # Errors
    /// It was told so much that its memory is to be spared.
    fn spare_its_memory(&mut self, now: Instant, more: usize, share: Share) -> Result<(), NotDone> {
        while self
            .writes
            .front()
            .is_some_and(|(first, _)| now >= *first + DAY)
        {
            self.writes.pop_front();
        }
        let is_extra = |of: Share| of == Share::ExtraHeat;
        let nine_tenths = |most: u32| most - most / 10;
        let rules: &[Rule] = match share {
            Share::OnAgain => &[(|of| of != Share::ExtraHeat, |most| most)],
            Share::MoreDegrees => &[(
                |of| of != Share::ExtraHeat,
                |most| most - (most / 10).div_ceil(2),
            )],
            Share::Once => &[(|_| true, |most| most - (most / 10).div_ceil(2))],
            Share::People => &[(|_| true, nine_tenths)],
            Share::ExtraHeat => &[(|_| true, nine_tenths), (is_extra, |most| most / 2)],
        };
        let MostWrites {
            in_an_hour,
            in_a_day,
        } = self.place.most_writes;
        let limits = [(HOUR, in_an_hour), (DAY, in_a_day)].into_iter();
        let limits = limits.flat_map(|limit| rules.iter().map(move |rule| (limit, rule)));
        let closed = limits.filter_map(|((length, most), (counts, part))| {
            let most = usize::try_from(part(most)).unwrap_or(usize::MAX);
            let lately = self.writes.iter().filter(|(_, share)| counts(*share));
            let lately = lately.map(|(then, _)| then);
            let lately: Vec<&Instant> = lately.filter(|then| now < **then + length).collect();
            let too_many = (lately.len() + more).checked_sub(most.saturating_add(1))?;
            // When so many of them are long enough ago.
            let last = lately.get(too_many).or_else(|| lately.last());
            Some(last.map_or(now, |then| **then) + length)
        });
        let Some(until) = closed.max().filter(|_| more > 0) else {
            return Ok(());
        };
        let hour = self.place.hour_in(until.duration_since(now));
        // Once, as long as it goes on.
        let last = self.enough.replace(now);
        if last.is_none_or(|last| now >= last + HOUR) {
            tracing::warn!(
                target: LOG,
                "{} was set so often that your home spares its memory until {hour} — look for a \
                 rule that switches it back and forth",
                self.about.name
            );
        }
        Err(NotDone::Enough(hour))
    }

    /// Go back to the usual warmth now. `answer` is given when the device is
    /// there.
    fn enough_heat(&mut self, answer: oneshot::Sender<Answer>) {
        self.end_extra_heat();
        // What has not been raised yet is not to be.
        let current = self.current.as_mut();
        if let Some(job) = current.filter(|job| matches!(job.why, For::MoreHeat(_))) {
            job.writes.truncate(1);
        }
        let jobs = std::mem::take(&mut self.jobs).into_iter();
        let (raising, others): (Vec<Job>, Vec<Job>) =
            jobs.partition(|job| matches!(job.why, For::MoreHeat(_)));
        self.jobs = others.into();
        for job in raising {
            self.end(job, &Ok(()));
        }
        self.going_back.push(answer);
        self.back_from = None;
        self.mind_the_way_back();
    }

    /// Have what has been raised go back from now on, and nothing else.
    fn end_extra_heat(&mut self) {
        let untouched = std::mem::take(&mut self.untouched);
        if let Some(mut record) = self.record.clone() {
            record.until = self.time();
            record
                .raised
                .retain(|raised| !untouched.contains(&raised.point));
            self.remember((!record.raised.is_empty()).then_some(record));
        }
    }

    /// Tell those who wait for the way back what became of it.
    fn is_back(&mut self, answer: &Answer) {
        for one in std::mem::take(&mut self.going_back) {
            let _ = one.send(answer.clone());
        }
    }

    /// Have `record` count, if it is in the file.
    fn save(&mut self, record: Option<Record>) -> io::Result<()> {
        self.place.records.keep(&self.about.key, record.clone())?;
        self.record = record;
        self.save_from = None;
        Ok(())
    }

    /// Have `record` count, and in the file as soon as that can be written.
    /// Until then the way back is known until the next restart.
    fn remember(&mut self, record: Option<Record>) {
        let was_waiting = self.save_from.is_some();
        let Err(error) = self.save(record.clone()) else {
            return;
        };
        self.record = record;
        self.save_from = Some(Instant::now() + self.place.pace.longest_pause);
        if !was_waiting {
            tracing::error!(
                target: LOG,
                "the way back to the usual warmth of {} cannot be saved ({error}) — check the disk \
                 of your home",
                self.about.name
            );
        }
    }

    /// What can be set back at `at`: what the device has said something about
    /// since it is there, or everything after a while.
    fn can_go_back(&self, record: &Record, at: Instant) -> Vec<Raised> {
        let is_late = at >= self.there_since + self.place.pace.first_words;
        let raised = record.raised.iter();
        raised
            .filter(|raised| is_late || self.says(raised.point).is_some())
            .cloned()
            .collect()
    }

    /// Whether something is warmer than usual, for a while.
    pub const fn has_extra_heat(&self) -> bool {
        self.record.is_some()
    }

    /// Whether extra heat is over and has not gone back yet.
    pub fn is_to_go_back(&self) -> bool {
        let record = self.record.as_ref();
        let is_out = |job: &Job| matches!(job.why, For::WayBack(_));
        record.is_some_and(|record| self.time() >= record.until)
            && !self.jobs.iter().chain(&self.current).any(is_out)
    }

    /// Begin the way back when the time is over, and end it when nothing is
    /// left to be set back.
    pub fn mind_the_way_back(&mut self) {
        if self.save_from.is_some_and(|from| Instant::now() >= from) {
            self.remember(self.record.clone());
        }
        let is_busy = |job: &Job| matches!(job.why, For::MoreHeat(_) | For::WayBack(_));
        if !self.is_there || self.jobs.iter().chain(&self.current).any(is_busy) {
            return;
        }
        let Some(mut record) = self.record.clone() else {
            self.is_back(&Ok(()));
            return;
        };
        let now = self.time();
        let is_over = record.is_over(now);
        record.forget_what_was_changed(&self.as_it_will_be());
        let raised = std::mem::take(&mut record.raised);
        let is_empty = raised.is_empty();
        let changed = Record { raised, ..record };
        if self.record.as_ref() != Some(&changed) || is_empty {
            self.remember((!is_empty).then(|| changed.clone()));
            if is_empty {
                self.is_back(&Ok(()));
            }
        }
        let at = Instant::now();
        if !is_over || is_empty || self.back_from.is_some_and(|from| at < from) {
            return;
        }
        for raised in self.can_go_back(&changed, at) {
            // Also if the device says that it is so already: it may not have
            // said yet that it was raised.
            self.jobs.push_back(Job {
                writes: VecDeque::from([Write {
                    point: raised.point,
                    value: raised.before,
                }]),
                from: at,
                at_the_latest: at,
                why: For::WayBack(raised.point),
            });
        }
    }

    /// What to write now, `None` if there is nothing or one is still out.
    pub fn next_write(&mut self, now: Instant) -> Option<Write> {
        if self.current.is_some() || !self.is_there {
            return None;
        }
        let gap = self.place.pace.between_writes;
        loop {
            let place = self.jobs.iter().position(|job| job.from <= now)?;
            let mut job = self.jobs.remove(place)?;
            if let For::Somebody(waiting) = &mut job.why {
                waiting.retain(|answer| !answer.is_closed());
                if waiting.is_empty() {
                    // Nobody waits for it any more.
                    continue;
                }
            }
            // It may be so by now, because somebody else has wished the same.
            // The way back is written in any case: it is the last word.
            if !matches!(job.why, For::WayBack(_)) {
                let writes = std::mem::take(&mut job.writes).into_iter();
                let missing = writes.filter(|write| !self.is_so(write.point, &write.value));
                job.writes = missing.collect();
                if job.writes.is_empty() {
                    self.end(job, &Ok(()));
                    continue;
                }
            }
            if self.last_write.is_some_and(|last| now < last + gap) {
                self.jobs.insert(place, job);
                return None;
            }
            let write = job.writes.front().cloned();
            let mut share = Share::ExtraHeat;
            if matches!(job.why, For::Somebody(_)) {
                let warmer = write.as_ref().and_then(|write| {
                    let is_doubtful = self.doubtful.contains(&write.point);
                    let readings = self.as_it_will_be();
                    warmer(&readings, write.point, &write.value, is_doubtful)
                });
                share = match warmer {
                    Some(Warmer::OnAgain) => Share::OnAgain,
                    Some(Warmer::MoreDegrees) => Share::MoreDegrees,
                    Some(Warmer::Once) => Share::Once,
                    None => Share::People,
                };
                if let Err(why) = self.spare_its_memory(now, 1, share) {
                    self.end(job, &Err(why));
                    continue;
                }
            }
            if let Some(write) = &write {
                self.untouched.remove(&write.point);
            }
            self.last_write = Some(now);
            self.writes.push_back((now, share));
            self.current = Some(job);
            return write;
        }
    }

    /// What became of the last write.
    pub fn written(&mut self, answer: &Answer) {
        let Some(mut job) = self.current.take() else {
            return;
        };
        let write = job.writes.pop_front();
        if let Some(write) = &write {
            // The device has never heard of what it cannot do.
            if answer.is_ok() || matches!(answer, Err(NotDone::CannotDoThat)) {
                self.doubtful.remove(&write.point);
            } else {
                self.doubtful.insert(write.point);
            }
        }
        if let (Ok(()), Some(Write { point, value })) = (answer, write) {
            let mut before = Vec::from_iter(self.says(point).cloned());
            if let Some(earlier) = self.taken.remove(&point) {
                before.extend(earlier.before);
                before.push(earlier.value);
            }
            before.dedup();
            let until = Instant::now() + SETTLED;
            self.taken.insert(
                point,
                Taken {
                    value,
                    before,
                    until,
                },
            );
        }
        if answer.is_ok() && !job.writes.is_empty() {
            self.jobs.push_front(job);
        } else {
            self.end(job, answer);
        }
    }

    fn end(&mut self, job: Job, answer: &Answer) {
        let waiting = match job.why {
            For::Somebody(waiting) => waiting,
            For::MoreHeat(waiting) => {
                if answer.is_err() {
                    // What has been raised goes back.
                    self.end_extra_heat();
                }
                waiting
            }
            For::WayBack(point) => {
                self.came_back(point, answer);
                return;
            }
        };
        for one in waiting {
            let _ = one.send(answer.clone());
        }
    }

    fn came_back(&mut self, point: Point, answer: &Answer) {
        if answer.is_err() {
            self.back_from = Some(Instant::now() + self.back_pause);
            self.back_pause = self.place.pace.next_pause(self.back_pause);
            self.is_back(answer);
            return;
        }
        self.back_pause = self.place.pace.first_pause;
        if let Some(mut record) = self.record.clone() {
            record.raised.retain(|raised| raised.point != point);
            let rest = (!record.raised.is_empty()).then_some(record);
            self.remember(rest);
        }
        if self.record.is_none() {
            self.is_back(&Ok(()));
        }
    }

    /// When [`next_write`](Self::next_write) has something, if nothing comes
    /// between.
    pub fn next_job(&self) -> Option<Instant> {
        if self.current.is_some() || !self.is_there {
            return None;
        }
        let gap = self
            .last_write
            .map(|last| last + self.place.pace.between_writes);
        let from = self.jobs.iter().map(|job| job.from).min()?;
        Some(gap.map_or(from, |gap| from.max(gap)))
    }

    /// When [`next_write`](Self::next_write) or the way back may have something
    /// to do.
    pub fn next_moment(&self) -> Option<Instant> {
        if !self.is_there {
            return None;
        }
        let now = Instant::now();
        let job = self.next_job();
        let back = self
            .record
            .as_ref()
            .filter(|_| self.jobs.is_empty() && self.current.is_none());
        let back = back.map(|record| {
            let left = record.until.saturating_sub(self.time()).max(0);
            if left == 0 && self.can_go_back(record, now).is_empty() {
                return self.there_since + self.place.pace.first_words;
            }
            // Somebody can set the clock, so it is looked at again soon.
            let left = Duration::from_secs(left.unsigned_abs()).min(self.place.pace.look_at_clock);
            let from = now + left.max(Duration::from_millis(10));
            self.back_from.map_or(from, |back| from.max(back))
        });
        job.into_iter().chain(back).chain(self.save_from).min()
    }

    /// Have the home show what the device says.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn show(&mut self) -> Result<(), Refused> {
        if !self.is_there {
            return Ok(());
        }
        let drawer = Drawer {
            about: &self.about,
            language: self.place.language,
            readings: &self.readings,
        };
        let mut all = drawer.all();
        if extra::is_possible(&self.readings) {
            let names = ["Extra heat", "Zusatzwärme", "Ek ısı"];
            let name = in_language(names, self.place.language);
            let mine = self.record.as_ref();
            let is_on = mine
                .is_some_and(|record| record.until > self.time() && record.is_done(&self.readings));
            let until = mine.filter(|_| is_on).map(|record| record.until);
            let state = if is_on { "on" } else { "off" };
            let shown = drawer.shown(
                "switch",
                "extra_heat",
                name,
                state,
                [("until", json!(until.and_then(|until| self.moment(until))))],
            );
            all.push((Thing::ExtraHeat, shown));
        }
        let mut gone: Vec<Thing> = self.entries.keys().copied().collect();
        for (thing, shown) in all {
            gone.retain(|known| *known != thing);
            self.show_one(thing, shown)?;
        }
        // The device says nothing about it now. It may again.
        for thing in gone {
            if let Some(entry) = self.entries.get_mut(&thing).filter(|entry| entry.is_told) {
                entry.is_told = false;
                unless_stopped(entry.own.set_available(false))?;
            }
        }
        Ok(())
    }

    /// The moment `until` as Home Assistant writes one.
    fn moment(&self, until: i64) -> Option<String> {
        let now = self.place.home.clock().now();
        let left = i64::checked_sub(until, now.unix_timestamp())?;
        let left = Duration::from_secs(u64::try_from(left).ok()?);
        let then = now.checked_add(left.try_into().ok()?)?;
        let (date, time, zone) = (then.date(), then.time(), then.offset());
        let sign = if zone.is_negative() { '-' } else { '+' };
        let (hours, minutes, _) = zone.as_hms();
        Some(format!(
            "{date}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
            time.hour(),
            time.minute(),
            time.second(),
            hours.unsigned_abs(),
            minutes.unsigned_abs()
        ))
    }

    fn show_one(&mut self, thing: Thing, shown: Shown) -> Result<(), Refused> {
        let known = self.entries.get(&thing);
        let is_new = known.is_none_or(|known| known.shown.entity != shown.entity);
        let is_same = known.is_some_and(|known| known.is_told && known.shown == shown);
        if is_same {
            return Ok(());
        }
        let own = if let (Some(known), false) = (known, is_new) {
            known.own.clone()
        } else {
            let to_look_at = ["sensor", "binary_sensor"];
            let control = (!to_look_at.contains(&shown.entity.domain.as_str())).then(|| {
                let way: Arc<dyn cave_home_hub::Control> = Arc::new(Way {
                    device: self.about.key.clone(),
                    thing,
                    orders: self.place.orders.clone(),
                });
                way
            });
            match self.place.home.add(shown.entity.clone(), control) {
                Ok(own) => own,
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(error) => {
                    tracing::error!(target: LOG, "a part of your heat pump cannot be shown: {error} — start your home again, and update it if that does not help");
                    return Ok(());
                }
            }
        };
        // It takes no commands any more, or some now: it is of another kind.
        if let Some(before) = known.filter(|known| known.own.domain() != own.domain()) {
            unless_stopped(before.own.set_available(false))?;
        }
        match own.report(&shown.state, shown.attributes.clone()) {
            Ok(()) => {
                let entry = Entry {
                    own,
                    shown,
                    is_told: true,
                };
                self.entries.insert(thing, entry);
            }
            Err(Refused::Stopped) => return Err(Refused::Stopped),
            // Somebody has removed it in the home. It is added again when the
            // device has something new to say about it.
            Err(_) => {
                self.entries.remove(&thing);
            }
        }
        Ok(())
    }
}

/// Nobody looks after it any more, for whatever reason. What it said last is not
/// how it is from now on.
impl Drop for Pump {
    fn drop(&mut self) {
        // The home may have stopped already.
        let _ = self.is_away(&NotDone::Ended);
    }
}

impl Place {
    /// The hour in so much `time`, by the clock on the wall.
    pub fn hour_in(&self, time: Duration) -> String {
        let then = self.home.clock().now() + time.min(DAY);
        format!("{:02}:{:02}", then.hour(), then.minute())
    }
}

/// Whether the switch for more heat has this unique id, and of which device.
pub fn device_with_more_heat(platform: &str, unique_id: &str) -> Option<String> {
    let device = unique_id.strip_suffix("-extra_heat")?;
    (platform == PLATFORM).then(|| device.to_owned())
}

/// An error only if the home has stopped. If it does not know an entity any
/// more, somebody else has removed it.
pub fn unless_stopped(told: Result<(), Refused>) -> Result<(), Refused> {
    match told {
        Err(stopped @ Refused::Stopped) => Err(stopped),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::entities::{About, Thing};
    use super::super::extra::{ExtraHeat, FILE_NAME, Records};
    use super::super::orders::{MoreHeat, NotDone, Order, Wish};
    use super::super::point::{Limits, Reading, Readings, Takes, Value, What};
    use super::super::{LOG, MostWrites, Pace};
    use super::{Place, Pump};
    use crate::Lang;
    use cave_home_hub::command::{Climate, HvacMode, Temperature};
    use cave_home_hub::{Command, ControlError, Home, HomeConfig};
    use std::error::Error;
    use std::path::PathBuf;
    use tokio::sync::{mpsc, oneshot};
    use tokio::time::Instant;

    fn pump(name: &str) -> Result<(Pump, PathBuf), Box<dyn Error>> {
        let name = format!("{LOG}-pump-{}-{name}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&folder);
        let home = Home::start(HomeConfig {
            data_dir: folder.clone(),
        })?;
        let about = About {
            key: "1".to_owned(),
            name: "Heat pump".to_owned(),
            maker: None,
            model: None,
            serial: None,
        };
        let place = Place {
            home,
            language: Lang::En,
            pace: Pace::default(),
            usual: ExtraHeat::default(),
            most_writes: MostWrites::default(),
            records: Records::open(folder.join(FILE_NAME))?,
            orders: mpsc::channel(1).0,
        };
        Ok((Pump::new(about, place), folder))
    }

    fn warm() -> Readings {
        with(47.0)
    }

    fn with(degrees: f64) -> Readings {
        let target = Reading {
            value: Some(Value::Number(degrees)),
            takes: Some(Takes::Number(Limits {
                min: 10.0,
                max: 60.0,
                step: 1.0,
            })),
        };
        Readings::from([(What::HotWaterTarget.of(0), target)])
    }

    fn order(thing: Thing, command: Command) -> (Order, oneshot::Receiver<Result<(), NotDone>>) {
        let (answer, answered) = oneshot::channel();
        let order = Order {
            device: "1".to_owned(),
            thing,
            wish: Wish::Command(command),
            answer,
        };
        (order, answered)
    }

    /// It went between the call and the order. Nothing is kept for later: the
    /// hot water would get warm hours after somebody has given up.
    #[tokio::test]
    async fn an_order_for_one_that_has_just_gone_is_refused() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("gone")?;
        pump.learn(warm())?;
        pump.is_away(&NotDone::Away)?;
        let target = Thing::One(What::HotWaterTarget.of(0));
        let (order, answered) = order(target, Command::Number(50.0));
        pump.take(order, Instant::now());
        assert_eq!(answered.await?, Err(NotDone::Away));
        pump.learn(warm())?;
        assert_eq!(pump.next_job(), None);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// The sun goes and comes back while the first way back is being written.
    #[tokio::test]
    async fn a_new_wish_during_the_way_back_has_a_way_back_too() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("once-more")?;
        let mut now = Instant::now();
        let mut writes = |pump: &mut Pump| {
            now += std::time::Duration::from_secs(60);
            let write = pump.next_write(now)?;
            write.value.number()
        };
        pump.learn(warm())?;
        let mut waiting = Vec::new();
        let mut switch = |pump: &mut Pump, command: Command| {
            let (order, answered) = order(Thing::ExtraHeat, command);
            waiting.push(answered);
            pump.take(order, Instant::now());
        };
        switch(&mut pump, Command::ON);
        assert_eq!(writes(&mut pump), Some(52.0));
        pump.written(&Ok(()));
        pump.learn(with(52.0))?;
        switch(&mut pump, Command::OFF);
        assert_eq!(writes(&mut pump), Some(47.0));
        switch(&mut pump, Command::ON);
        pump.written(&Ok(()));
        pump.learn(with(47.0))?;
        assert_eq!(writes(&mut pump), Some(52.0));
        pump.written(&Ok(()));
        pump.learn(with(52.0))?;
        switch(&mut pump, Command::OFF);
        assert_eq!(writes(&mut pump), Some(47.0));
        pump.written(&Ok(()));
        for answered in waiting {
            assert_eq!(answered.await?, Ok(()));
        }
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// Whoever has switched it off does not wait for hours because somebody else
    /// has switched it on again.
    /// Have `pump` switched and everything written, by a maker that takes it and
    /// still says `says`.
    fn switched(
        pump: &mut Pump,
        now: &mut Instant,
        wish: Wish,
        says: f64,
    ) -> Result<Vec<f64>, Box<dyn Error>> {
        let (mut order, _answered) = order(Thing::ExtraHeat, Command::ON);
        order.wish = wish;
        pump.take(order, *now);
        let mut written = Vec::new();
        loop {
            *now += std::time::Duration::from_secs(10);
            let Some(write) = pump.next_write(*now) else {
                pump.learn(with(says))?;
                return Ok(written);
            };
            written.extend(write.value.number());
            pump.written(&Ok(()));
        }
    }

    /// The maker says for a while how it was before.
    #[tokio::test]
    async fn extra_heat_that_grows_goes_back_all_the_way() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("grows")?;
        let mut now = Instant::now();
        pump.learn(with(50.0))?;
        let to = |hot_water: f64| {
            Wish::MoreHeat(MoreHeat {
                hot_water: Some(hot_water),
                ..MoreHeat::default()
            })
        };
        let off = Wish::Command(Command::OFF);
        assert_eq!(switched(&mut pump, &mut now, to(55.0), 50.0)?, [55.0]);
        // It is in the answers when more is wanted already, and stays there.
        assert_eq!(switched(&mut pump, &mut now, to(58.0), 55.0)?, [58.0]);
        pump.learn(with(55.0))?;
        assert_eq!(switched(&mut pump, &mut now, off, 58.0)?, [50.0]);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// Clouds come and go faster than the maker says what has become of it.
    #[tokio::test]
    async fn the_usual_warmth_does_not_climb() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("clouds")?;
        let mut now = Instant::now();
        pump.learn(with(50.0))?;
        for says in [50.0, 55.0, 55.0] {
            let on = Wish::Command(Command::ON);
            assert_eq!(switched(&mut pump, &mut now, on, says)?, [55.0]);
            let off = Wish::Command(Command::OFF);
            assert_eq!(switched(&mut pump, &mut now, off, 55.0)?, [50.0]);
        }
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[tokio::test]
    async fn one_that_nobody_looks_after_any_more_is_not_there() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("dropped")?;
        pump.learn(warm())?;
        let home = pump.place.home.clone();
        let states = || -> Vec<String> {
            let states = home.states().all(None).into_iter();
            states.map(|state| state.state).collect()
        };
        assert!(states().contains(&"47".to_owned()));
        drop(pump);
        assert!(states().iter().all(|state| state == "unavailable"));
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// It is back, and says for a long time nothing about what was raised. Then
    /// it is set back all the same.
    #[tokio::test(start_paused = true)]
    async fn the_way_back_waits_for_a_word_and_not_for_ever() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("no-word")?;
        let mut now = Instant::now();
        pump.learn(warm())?;
        let on = Wish::Command(Command::ON);
        assert_eq!(switched(&mut pump, &mut now, on, 52.0)?, [52.0]);
        pump.is_away(&NotDone::Away)?;
        if let Some(record) = &mut pump.record {
            record.until = 0;
        }
        let outside = Reading::of(Some(Value::Number(3.0)));
        let outside = Readings::from([(What::OutsideTemperature.of(0), outside)]);
        pump.learn(outside.clone())?;
        assert_eq!(pump.next_job(), None);
        let wait = pump.next_moment().ok_or("it is forgotten")? - Instant::now();
        assert!(wait > std::time::Duration::from_secs(60), "{wait:?}");
        tokio::time::advance(wait).await;
        pump.learn(outside)?;
        let write = pump.next_write(now + wait * 2).ok_or("nothing")?;
        assert_eq!(write.value, Value::Number(47.0));
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// The hub was gone just after it had raised the water, and the maker still
    /// says how it was before that. That is no reason to leave it warm.
    #[tokio::test]
    async fn the_way_back_is_written_whatever_the_device_says() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("last-word")?;
        let mut now = Instant::now();
        pump.learn(warm())?;
        let on = Wish::Command(Command::ON);
        assert_eq!(switched(&mut pump, &mut now, on, 47.0)?, [52.0]);
        if let Some(mut record) = pump.record.clone() {
            record.until = 0;
            pump.place.records.keep("1", Some(record))?;
        }
        let mut after = Pump::new(pump.about.clone(), pump.place.clone());
        after.learn(warm())?;
        let write = after.next_write(now).ok_or("nothing")?;
        assert_eq!(write.value, Value::Number(47.0));
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[tokio::test]
    async fn the_same_wish_of_many_is_written_once() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("many")?;
        let mut now = Instant::now();
        pump.learn(warm())?;
        let mut waiting = Vec::new();
        let mut writes = 0;
        for _ in 0..6 {
            let (order, answered) = order(Thing::ExtraHeat, Command::ON);
            pump.take(order, now);
            waiting.push(answered);
            writes += usize::from(pump.next_write(now).is_some());
        }
        assert_eq!(writes, 1);
        pump.written(&Ok(()));
        now += std::time::Duration::from_secs(10);
        assert_eq!(pump.next_write(now), None);
        for answered in waiting {
            assert_eq!(answered.await?, Ok(()));
        }
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// A rule that goes back and forth, as somebody wants it.
    #[tokio::test]
    async fn there_is_an_end_to_what_is_written_in_an_hour() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("often")?;
        pump.place.most_writes = MostWrites {
            in_an_hour: 4,
            in_a_day: 6,
        };
        let began = Instant::now();
        let minutes = |minutes: u64| began + std::time::Duration::from_secs(minutes * 60);
        pump.learn(warm())?;
        let set = |pump: &mut Pump, degrees: f64, now: Instant| {
            let target = Thing::One(What::HotWaterTarget.of(0));
            let (order, mut answered) = order(target, Command::Number(degrees));
            pump.take(order, now);
            let later = now + std::time::Duration::from_secs(40);
            if pump.next_write(later).is_some() {
                pump.written(&Ok(()));
            }
            answered.try_recv()
        };
        for time in [0, 1, 2] {
            let degrees = if time % 2 == 0 { 48.0 } else { 49.0 };
            assert_eq!(set(&mut pump, degrees, minutes(time))?, Ok(()));
        }
        // Extra heat, which has a way back in any case.
        let (on, _on) = order(Thing::ExtraHeat, Command::ON);
        pump.take(on, minutes(3));
        assert!(pump.next_write(minutes(4)).is_some());
        pump.written(&Ok(()));
        let refused = set(&mut pump, 45.0, minutes(5))?;
        assert!(matches!(refused, Err(NotDone::Enough(_))), "{refused:?}");
        let (again, mut answered) = order(Thing::ExtraHeat, Command::OFF);
        pump.take(again, minutes(6));
        assert!(pump.next_write(minutes(7)).is_some());
        pump.written(&Ok(()));
        assert_eq!(answered.try_recv()?, Ok(()));
        let (more, mut answered) = order(Thing::ExtraHeat, Command::ON);
        pump.take(more, minutes(8));
        assert!(matches!(answered.try_recv()?, Err(NotDone::Enough(_))));
        assert!(pump.record.is_none());
        // An hour later there is one left for the day, and then none.
        assert_eq!(set(&mut pump, 45.0, minutes(70))?, Ok(()));
        assert!(set(&mut pump, 46.0, minutes(140))?.is_err());
        assert_eq!(set(&mut pump, 46.0, minutes(25 * 60))?, Ok(()));
        // What is older than a day is not kept.
        assert_eq!(pump.writes.len(), 2);
        // The longer of the two pauses is the one that is named.
        pump.place.most_writes = MostWrites {
            in_an_hour: 1,
            in_a_day: 1,
        };
        let in_minutes = |minutes: u64| std::time::Duration::from_secs(minutes * 60);
        let early = pump.place.hour_in(in_minutes(24 * 60 - 20));
        let refused = set(&mut pump, 47.0, minutes(25 * 60 + 20))?;
        let late = pump.place.hour_in(in_minutes(24 * 60 - 19));
        let Err(NotDone::Enough(hour)) = refused else {
            return Err(format!("{refused:?}").into());
        };
        assert!([early, late].contains(&hour), "{hour}");
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// The disk takes nothing any more when everything is as before.
    #[tokio::test]
    async fn a_file_that_stays_is_no_reason_to_hurry() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("stays")?;
        let mut now = Instant::now();
        pump.learn(warm())?;
        let on = Wish::Command(Command::ON);
        assert_eq!(switched(&mut pump, &mut now, on, 52.0)?, [52.0]);
        let path = folder.join(FILE_NAME);
        std::fs::remove_file(&path)?;
        std::fs::create_dir(&path)?;
        let off = Wish::Command(Command::OFF);
        assert_eq!(switched(&mut pump, &mut now, off, 47.0)?, [47.0]);
        let wait = pump.next_moment().ok_or("it is forgotten")? - Instant::now();
        assert!(wait > std::time::Duration::from_secs(60), "{wait:?}");
        assert_eq!(pump.next_job(), None);
        std::fs::remove_dir(&path)?;
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[tokio::test]
    async fn a_new_wish_ends_the_waiting_for_the_way_back() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("no-waiting")?;
        pump.learn(warm())?;
        let now = Instant::now();
        let (on, _on) = order(Thing::ExtraHeat, Command::ON);
        pump.take(on, now);
        assert!(pump.next_write(now).is_some());
        pump.written(&Ok(()));
        pump.learn(with(52.0))?;
        let (off, mut off_answered) = order(Thing::ExtraHeat, Command::OFF);
        pump.take(off, now);
        assert!(off_answered.try_recv().is_err());
        let (again, _again) = order(Thing::ExtraHeat, Command::ON);
        pump.take(again, now);
        assert_eq!(off_answered.try_recv()?, Ok(()));
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[tokio::test]
    async fn what_nobody_waits_for_any_more_is_not_begun() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("given-up")?;
        pump.learn(warm())?;
        let (order, answered) = order(Thing::ExtraHeat, Command::ON);
        drop(answered);
        pump.take(order, Instant::now());
        assert_eq!(pump.next_job(), None);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[tokio::test]
    async fn what_nobody_waits_for_any_more_is_not_written() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("too-late")?;
        pump.learn(warm())?;
        let target = Thing::One(What::HotWaterTarget.of(0));
        let (order, answered) = order(target, Command::Number(50.0));
        pump.take(order, Instant::now());
        let due = pump.next_job().ok_or("nothing to do")?;
        drop(answered);
        assert_eq!(pump.next_write(due), None);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    fn minutes(minutes: u64) -> std::time::Duration {
        std::time::Duration::from_secs(minutes * 60)
    }

    /// A circuit that says `mode` and takes these, beside the hot water.
    fn heating(mode: &str) -> Readings {
        let words = ["standby", "heating", "cooling"].map(str::to_owned);
        let mode = Reading {
            value: Some(Value::Text(mode.to_owned())),
            takes: Some(Takes::Words(words.to_vec())),
        };
        let mut readings = warm();
        readings.insert(What::Mode.of(0), mode);
        readings
    }

    /// The answer, and what was written.
    type Done = (Result<(), NotDone>, Vec<Value>);

    /// Have `command` done at `thing`, by a heat pump that takes all of it. The
    /// answer and what was written.
    fn done(
        pump: &mut Pump,
        now: Instant,
        thing: Thing,
        command: Command,
    ) -> Result<Done, Box<dyn Error>> {
        let (order, mut answered) = order(thing, command);
        pump.take(order, now);
        let mut written = Vec::new();
        for seconds in [40, 50, 60] {
            let Some(write) = pump.next_write(now + std::time::Duration::from_secs(seconds)) else {
                break;
            };
            written.push(write.value.clone());
            let mut readings = pump.readings.clone();
            if let Some(reading) = readings.get_mut(&write.point) {
                reading.value = Some(write.value);
            }
            pump.written(&Ok(()));
            pump.learn(readings)?;
        }
        Ok((answered.try_recv()?, written))
    }

    /// Somebody cooks, and the sun is there again before the water is set back.
    #[tokio::test]
    async fn what_is_wished_during_the_way_back_counts_as_well() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("hob")?;
        let mut now = Instant::now();
        pump.learn(warm())?;
        assert!(
            done(&mut pump, now, Thing::ExtraHeat, Command::ON)?
                .0
                .is_ok()
        );
        let mut writes = 1;
        for _ in 0..360 {
            now += std::time::Duration::from_secs(20);
            let (off, _off) = order(Thing::ExtraHeat, Command::OFF);
            pump.take(off, now);
            let back = pump.next_write(now);
            let (on, _on) = order(Thing::ExtraHeat, Command::ON);
            pump.take(on, now);
            if back.is_some() {
                writes += 1;
                pump.written(&Ok(()));
                pump.learn(with(47.0))?;
            }
            if pump
                .next_write(now + std::time::Duration::from_secs(10))
                .is_some()
            {
                writes += 1;
                pump.written(&Ok(()));
                pump.learn(with(52.0))?;
            }
        }
        assert!((10..=62).contains(&writes), "{writes}");
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// A window that is opened and closed all day long.
    #[tokio::test]
    async fn a_circuit_can_always_be_switched_on_again() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("window")?;
        let mut now = Instant::now();
        pump.learn(heating("heating"))?;
        let circuit = Thing::Heating(0);
        // An odd number of them, so that the last one is an off.
        let water = Thing::One(water_point());
        let (_, written) = done(&mut pump, now, water, Command::Number(48.0))?;
        let (mut writes, mut refused) = (written.len(), 0);
        for _ in 0..300 {
            now += minutes(2);
            let off = Command::Climate(Climate::Off);
            let (answer, written) = done(&mut pump, now, circuit, off)?;
            writes += written.len();
            refused += usize::from(answer.is_err());
            now += minutes(2);
            let on = Command::Climate(Climate::On(None));
            let (answer, written) = done(&mut pump, now, circuit, on)?;
            writes += written.len();
            assert_eq!(answer, Ok(()));
            let says = pump.says(What::Mode.of(0)).and_then(Value::text);
            assert_eq!(says, Some("heating"));
        }
        assert!(refused > 100, "{refused}");
        assert!(writes <= 100, "{writes}");
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// It does not take it. That is tried a few times, and not for ever.
    #[tokio::test]
    async fn on_again_has_an_end_as_well() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("stubborn")?;
        let mut now = Instant::now();
        pump.learn(heating("standby"))?;
        let mut writes = 0;
        for _ in 0..300 {
            now += minutes(1);
            let on = Command::Climate(Climate::On(None));
            let (order, _answered) = order(Thing::Heating(0), on);
            pump.take(order, now);
            if pump.next_write(now).is_some() {
                writes += 1;
                pump.written(&Err(NotDone::NotTaken));
            }
        }
        assert!((90..=100).contains(&writes), "{writes}");
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// The heat pump is there: "cannot be reached" would send somebody to it.
    #[test]
    fn whoever_is_refused_is_told_why_and_nothing_else() {
        let why = ControlError::from(NotDone::Enough("18:00".to_owned()));
        assert!(matches!(&why, ControlError::Unsuitable(_)), "{why:?}");
        assert!(why.to_string().contains("until 18:00"), "{why}");
    }

    /// Fifty clouds before the evening.
    #[tokio::test]
    async fn extra_heat_leaves_room_for_people() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("room")?;
        let mut now = Instant::now();
        pump.learn(warm())?;
        for _ in 0..50 {
            now += minutes(3);
            let _ = done(&mut pump, now, Thing::ExtraHeat, Command::ON)?;
            now += minutes(3);
            assert_eq!(
                done(&mut pump, now, Thing::ExtraHeat, Command::OFF)?.0,
                Ok(())
            );
        }
        let water = Thing::One(What::HotWaterTarget.of(0));
        for degrees in 0..20 {
            now += minutes(5);
            let wish = Command::Number(30.0 + f64::from(degrees));
            assert_eq!(done(&mut pump, now, water, wish)?.0, Ok(()));
        }
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cooling_of_the_summer_is_over_in_autumn() -> Result<(), Box<dyn Error>> {
        for (days, word) in [(1, "cooling"), (8, "heating")] {
            let (mut pump, folder) = pump(&format!("autumn-{days}"))?;
            pump.learn(heating("cooling"))?;
            pump.learn(heating("standby"))?;
            tokio::time::advance(minutes(days * 24 * 60)).await;
            pump.learn(heating("standby"))?;
            let on = Command::Climate(Climate::On(None));
            let (_, written) = done(&mut pump, Instant::now(), Thing::Heating(0), on)?;
            assert_eq!(written, [Value::Text(word.to_owned())]);
            std::fs::remove_dir_all(folder)?;
        }
        Ok(())
    }

    /// Nobody knows whether the last command has arrived.
    #[tokio::test]
    async fn after_an_error_it_is_said_once_more() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("once-more-47")?;
        let now = Instant::now();
        pump.learn(warm())?;
        let water = Thing::One(What::HotWaterTarget.of(0));
        let (up, _up) = order(water, Command::Number(58.0));
        pump.take(up, now);
        assert!(pump.next_write(now + minutes(1)).is_some());
        pump.written(&Err(NotDone::NotTaken));
        let (_, written) = done(&mut pump, now + minutes(2), water, Command::Number(47.0))?;
        assert_eq!(written, [Value::Number(47.0)]);
        // It says so now.
        pump.is_said(water_point());
        let (_, written) = done(&mut pump, now + minutes(4), water, Command::Number(47.0))?;
        assert_eq!(written, []);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// The heating may be off by now, although it says that it is on.
    #[tokio::test]
    async fn a_circuit_that_has_not_answered_is_told_to_be_on() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("maybe-off")?;
        let now = Instant::now();
        pump.learn(heating("heating"))?;
        let circuit = Thing::Heating(0);
        let (off, _off) = order(circuit, Command::Climate(Climate::Off));
        pump.take(off, now);
        assert!(pump.next_write(now).is_some());
        pump.written(&Err(NotDone::NotTaken));
        let on = Command::Climate(Climate::On(None));
        let (answer, written) = done(&mut pump, now + minutes(1), circuit, on)?;
        assert_eq!(answer, Ok(()));
        assert_eq!(written, [Value::Text("heating".to_owned())]);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    const fn water_point() -> super::Point {
        What::HotWaterTarget.of(0)
    }

    /// Some makers need longer than others for what they have been told.
    #[tokio::test(start_paused = true)]
    async fn a_maker_that_is_very_late_does_not_cost_the_way_back() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("very-late")?;
        let mut now = Instant::now();
        pump.learn(with(50.0))?;
        for (to, says) in [(55.0, 55.0), (58.0, 55.0)] {
            let wish = MoreHeat {
                hot_water: Some(to),
                ..MoreHeat::default()
            };
            assert_eq!(
                switched(&mut pump, &mut now, Wish::MoreHeat(wish), says)?,
                [to]
            );
        }
        tokio::time::advance(minutes(10)).await;
        pump.learn(with(55.0))?;
        pump.learn(with(58.0))?;
        now += minutes(10);
        let off = Wish::Command(Command::OFF);
        assert_eq!(switched(&mut pump, &mut now, off, 50.0)?, [50.0]);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// The cloud is there before the rooms have been raised.
    #[tokio::test]
    async fn what_has_not_been_raised_yet_is_left_alone() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("half")?;
        let mut now = Instant::now();
        let mut readings = warm();
        let mut rooms = with(21.0);
        if let Some(room) = rooms.remove(&water_point()) {
            readings.insert(What::NormalTemperature.of(0), room);
        }
        pump.learn(readings)?;
        let (mut on, mut on_answered) = order(Thing::ExtraHeat, Command::ON);
        on.wish = Wish::MoreHeat(MoreHeat {
            hot_water: Some(55.0),
            rooms_by: Some(1.0),
            ..MoreHeat::default()
        });
        pump.take(on, now);
        let first = pump.next_write(now).ok_or("nothing")?;
        assert_eq!(first.point, water_point());
        let (off, mut off_answered) = order(Thing::ExtraHeat, Command::OFF);
        pump.take(off, now);
        pump.written(&Ok(()));
        pump.mind_the_way_back();
        let mut written = Vec::new();
        for _ in 0..4 {
            now += minutes(1);
            written.extend(pump.next_write(now));
            pump.written(&Ok(()));
            pump.mind_the_way_back();
        }
        let back = super::Write {
            point: water_point(),
            value: Value::Number(47.0),
        };
        assert_eq!(written, [back]);
        assert_eq!(on_answered.try_recv()?, Ok(()));
        assert_eq!(off_answered.try_recv()?, Ok(()));
        assert!(pump.record.is_none());
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// A circuit that heats, with its programmes and how warm they are.
    fn rooms() -> Readings {
        // How warm it is with `eco` it does not say.
        let words = ["normal", "reduced", "eco"].map(str::to_owned);
        let program = Reading {
            value: Some(Value::Text("normal".to_owned())),
            takes: Some(Takes::Words(words.to_vec())),
        };
        let degrees = |degrees: f64| with(degrees).into_values().next().unwrap_or_default();
        let mut readings = heating("heating");
        readings.insert(What::Program.of(0), program);
        readings.insert(What::NormalTemperature.of(0), degrees(21.0));
        readings.insert(What::ReducedTemperature.of(0), degrees(16.0));
        readings
    }

    /// Somebody who is cold in the evening does not hear that it was changed too
    /// often in the morning, however it was made colder.
    #[tokio::test]
    async fn the_rooms_can_always_be_made_warmer_again() -> Result<(), Box<dyn Error>> {
        let temperature = |to: f64| {
            Command::Climate(Climate::Temperature {
                to: Temperature::To(to),
                mode: None,
            })
        };
        let preset = |name: &str| Command::Climate(Climate::Preset(name.to_owned()));
        let mode = |mode: HvacMode| Command::Climate(Climate::Mode(mode));
        for (name, colder, warmer) in [
            ("degrees", temperature(10.0), temperature(21.0)),
            ("preset", preset("sleep"), preset("home")),
            ("preset without degrees", preset("eco"), preset("home")),
            ("mode", mode(HvacMode::Cool), mode(HvacMode::Auto)),
        ] {
            let (mut pump, folder) = pump(&format!("warmer-{name}"))?;
            let mut now = Instant::now();
            pump.learn(rooms())?;
            let water = Thing::One(water_point());
            let (_, written) = done(&mut pump, now, water, Command::Number(48.0))?;
            let (mut writes, mut refused) = (written.len(), 0);
            for _ in 0..200 {
                now += minutes(2);
                let (answer, written) = done(&mut pump, now, Thing::Heating(0), colder.clone())?;
                writes += written.len();
                refused += usize::from(answer.is_err());
                now += minutes(2);
                let (answer, written) = done(&mut pump, now, Thing::Heating(0), warmer.clone())?;
                writes += written.len();
                assert_eq!(answer, Ok(()), "{name}");
            }
            assert!(refused > 50, "{name}: {refused}");
            assert!(writes <= 100, "{name}: {writes}");
            std::fs::remove_dir_all(folder)?;
        }
        Ok(())
    }

    /// Warmer and warmer, step by step: that is not to cost another circuit its way
    /// back from off.
    #[tokio::test]
    async fn steps_to_a_warmer_room_leave_something_for_on_again() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("steps")?;
        let mut now = Instant::now();
        let mut readings = rooms();
        for (point, reading) in heating("heating") {
            if point.what == What::Mode {
                readings.insert(What::Mode.of(1), reading);
            }
        }
        pump.learn(readings)?;
        for step in 0..89 {
            now += minutes(4);
            let to = if step % 2 == 0 { 48.0 } else { 49.0 };
            let water = Thing::One(water_point());
            assert_eq!(done(&mut pump, now, water, Command::Number(to))?.0, Ok(()));
        }
        now += minutes(4);
        let off = Command::Climate(Climate::Off);
        assert_eq!(done(&mut pump, now, Thing::Heating(1), off)?.0, Ok(()));
        for step in 1..20 {
            now += minutes(4);
            let to = Temperature::To(21.0 + f64::from(step));
            let warmer = Command::Climate(Climate::Temperature { to, mode: None });
            let (answer, _) = done(&mut pump, now, Thing::Heating(0), warmer)?;
            assert!(step > 1 || answer.is_ok());
        }
        now += minutes(4);
        let on = Command::Climate(Climate::On(None));
        assert_eq!(done(&mut pump, now, Thing::Heating(1), on)?.0, Ok(()));
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// Everything is off or cold with the last commands of a day. Each circuit gets
    /// warm again on the same day, and the water as well, whatever comes first.
    #[tokio::test]
    async fn every_circuit_can_be_warm_again() -> Result<(), Box<dyn Error>> {
        let off = Command::Climate(Climate::Off);
        let on = Command::Climate(Climate::On(None));
        let degrees = |to: f64| {
            let to = Temperature::To(to);
            Command::Climate(Climate::Temperature { to, mode: None })
        };
        for (name, colder, warmer) in [("off", off, on), ("cold", degrees(10.0), degrees(21.0))] {
            for is_water_first in [true, false] {
                let (mut pump, folder) = pump(&format!("every-{name}-{is_water_first}"))?;
                let mut readings = rooms();
                for (point, reading) in rooms() {
                    if point.what.is_of_a_circuit() {
                        for circuit in 1..4 {
                            readings.insert(point.what.of(circuit), reading.clone());
                        }
                    }
                }
                pump.learn(readings)?;
                let mut now = Instant::now();
                let mut set = |thing: Thing, command: &Command, pause: u64| {
                    now += minutes(pause);
                    done(&mut pump, now, thing, command.clone()).map(|(answer, _)| answer)
                };
                let water = Thing::One(water_point());
                for step in 0..85 {
                    let to = if step % 2 == 0 { 48.0 } else { 49.0 };
                    assert_eq!(set(water, &Command::Number(to), 4)?, Ok(()));
                }
                for circuit in 0..4 {
                    assert_eq!(set(Thing::Heating(circuit), &colder, 4)?, Ok(()));
                }
                assert_eq!(set(water, &Command::Number(10.0), 4)?, Ok(()));
                // It is the last one that is not for somebody who is cold.
                let refused = set(water, &Command::Number(11.0), 4)?;
                assert!(matches!(refused, Err(NotDone::Enough(_))), "{refused:?}");
                if is_water_first {
                    assert_eq!(set(water, &Command::Number(48.0), 4)?, Ok(()));
                }
                for circuit in 0..4 {
                    let answer = set(Thing::Heating(circuit), &warmer, 4)?;
                    assert_eq!(answer, Ok(()), "{name} {circuit}");
                }
                assert_eq!(set(water, &Command::Number(48.0), 4)?, Ok(()));
                std::fs::remove_dir_all(folder)?;
            }
        }
        Ok(())
    }

    /// Step by step, and then at once: that is possible after any number of steps.
    #[tokio::test]
    async fn after_small_steps_it_can_be_warm_at_once() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("small-steps")?;
        let mut now = Instant::now();
        pump.learn(rooms())?;
        let degrees = |to: f64| {
            let to = Temperature::To(to);
            Command::Climate(Climate::Temperature { to, mode: None })
        };
        let mut set = |thing: Thing, command: Command| {
            now += minutes(4);
            done(&mut pump, now, thing, command).map(|(answer, _)| answer.is_ok())
        };
        for step in 0..89 {
            let to = if step % 2 == 0 { 48.0 } else { 49.0 };
            assert!(set(Thing::One(water_point()), Command::Number(to))?);
        }
        let room = Thing::Heating(0);
        for (to, is_done) in [
            (10.0, true),
            (11.0, true),
            (12.0, true),
            (13.0, true),
            (14.0, true),
            (15.0, true),
            (16.0, false),
            (21.0, true),
            // Colder is for tomorrow.
            (10.0, false),
        ] {
            assert_eq!(set(room, degrees(to))?, is_done, "{to}");
        }
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// Somebody who wants a shower in the evening does not hear that the water was set
    /// too often in the morning.
    #[tokio::test]
    async fn the_hot_water_can_be_made_warm_again() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("water-again")?;
        let mut now = Instant::now();
        pump.learn(heating("heating"))?;
        let off = Command::Climate(Climate::Off);
        let (_, written) = done(&mut pump, now, Thing::Heating(0), off)?;
        let (mut writes, mut refused) = (written.len(), 0);
        let water = Thing::One(water_point());
        for _ in 0..200 {
            now += minutes(2);
            let (answer, written) = done(&mut pump, now, water, Command::Number(10.0))?;
            writes += written.len();
            refused += usize::from(answer.is_err());
            now += minutes(2);
            let (answer, written) = done(&mut pump, now, water, Command::Number(48.0))?;
            writes += written.len();
            assert_eq!(answer, Ok(()));
        }
        assert!(refused > 50, "{refused}");
        assert!(writes <= 100, "{writes}");
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// Nobody knows whether it is cold now, and it is to be warm in any case.
    #[tokio::test]
    async fn after_an_error_the_water_can_be_warm_as_well() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("water-doubt")?;
        let mut now = Instant::now();
        pump.learn(warm())?;
        let water = Thing::One(water_point());
        for step in 0..89 {
            now += minutes(4);
            let to = if step % 2 == 0 { 48.0 } else { 49.0 };
            assert_eq!(done(&mut pump, now, water, Command::Number(to))?.0, Ok(()));
        }
        now += minutes(4);
        let (colder, _answer) = order(water, Command::Number(10.0));
        pump.take(colder, now);
        assert!(pump.next_write(now + minutes(1)).is_some());
        pump.written(&Err(NotDone::NotTaken));
        now += minutes(4);
        let (answer, written) = done(&mut pump, now, water, Command::Number(48.0))?;
        assert_eq!((answer, written), (Ok(()), vec![Value::Number(48.0)]));
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// A rule goes up step by step, and somebody presses the button for hot water
    /// again and again. Neither is to cost the rooms their way back from off.
    #[tokio::test]
    async fn the_hot_water_leaves_something_for_the_rooms() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("water-steps")?;
        let mut now = Instant::now();
        let once = Reading {
            value: Some(Value::Yes(false)),
            takes: Some(Takes::Yes),
        };
        let mut readings = heating("heating");
        readings.insert(What::HotWaterOnce.of(0), once.clone());
        pump.learn(readings)?;
        let water = Thing::One(water_point());
        for step in 0..89 {
            now += minutes(4);
            let to = if step % 2 == 0 { 41.0 } else { 42.0 };
            assert_eq!(done(&mut pump, now, water, Command::Number(to))?.0, Ok(()));
        }
        now += minutes(4);
        let off = Command::Climate(Climate::Off);
        assert_eq!(done(&mut pump, now, Thing::Heating(0), off)?.0, Ok(()));
        for degrees in 42..50 {
            now += minutes(4);
            let warmer = Command::Number(f64::from(degrees));
            let answer = done(&mut pump, now, water, warmer)?.0;
            assert!(matches!(answer, Err(NotDone::Enough(_))), "{degrees}");
        }
        let mut pressed = 0;
        for _ in 0..20 {
            now += minutes(4);
            let answer = done(&mut pump, now, Thing::HotWaterNow, Command::Press)?.0;
            pressed += usize::from(answer.is_ok());
            // It has made the water hot, and says so.
            let mut readings = pump.readings.clone();
            readings.insert(What::HotWaterOnce.of(0), once.clone());
            pump.taken.clear();
            pump.learn(readings)?;
        }
        assert_eq!(pressed, 5);
        now += minutes(4);
        let on = Command::Climate(Climate::On(None));
        assert_eq!(done(&mut pump, now, Thing::Heating(0), on)?.0, Ok(()));
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// A rule that presses the button all day, on a day with many clouds: the heat
    /// pump is not told more than on any other day.
    #[tokio::test]
    async fn the_button_has_an_end_beside_extra_heat() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("water-button")?;
        let mut now = Instant::now();
        let once = Reading {
            value: Some(Value::Yes(false)),
            takes: Some(Takes::Yes),
        };
        let mut readings = warm();
        readings.insert(What::HotWaterOnce.of(0), once.clone());
        pump.learn(readings)?;
        for _ in 0..50 {
            for command in [Command::ON, Command::OFF] {
                now += minutes(3);
                let _ = done(&mut pump, now, Thing::ExtraHeat, command)?;
            }
        }
        for _ in 0..200 {
            now += minutes(3);
            let _ = done(&mut pump, now, Thing::HotWaterNow, Command::Press)?;
            // It has made the water hot, and says so.
            let mut readings = pump.readings.clone();
            readings.insert(What::HotWaterOnce.of(0), once.clone());
            pump.taken.clear();
            pump.learn(readings)?;
        }
        assert_eq!(pump.writes.len(), 95);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// Whether it is colder now is not known. It is to be warm in any case.
    #[tokio::test]
    async fn after_an_error_there_is_room_as_well() -> Result<(), Box<dyn Error>> {
        let (mut pump, folder) = pump("doubt")?;
        let mut now = Instant::now();
        pump.learn(rooms())?;
        for step in 0..89 {
            now += minutes(4);
            let to = if step % 2 == 0 { 48.0 } else { 49.0 };
            let water = Thing::One(water_point());
            assert_eq!(done(&mut pump, now, water, Command::Number(to))?.0, Ok(()));
        }
        now += minutes(4);
        let temperature = |to: f64| {
            let to = Temperature::To(to);
            Command::Climate(Climate::Temperature { to, mode: None })
        };
        let (colder, _answer) = order(Thing::Heating(0), temperature(10.0));
        pump.take(colder, now);
        assert!(pump.next_write(now + minutes(1)).is_some());
        pump.written(&Err(NotDone::NotTaken));
        now += minutes(4);
        let (answer, written) = done(&mut pump, now, Thing::Heating(0), temperature(21.0))?;
        assert_eq!((answer, written), (Ok(()), vec![Value::Number(21.0)]));
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }
}
