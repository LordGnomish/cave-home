// SPDX-License-Identifier: Apache-2.0
//! One strip, from the first question to the end of the adapter.
//!
//! One task does everything for a strip: a small computer on the wall takes
//! one question at a time. What somebody wants comes before what the home
//! wants to know, unless there is a doubt that the strip is there at all.

use super::entities::{Known, Thing};
use super::orders::{Answer, NotDone, Order, Way, Wish};
use super::way::{Line, NoAnswer, Question, REPORT, ask};
use super::{Address, LOG, Pace, Places};
use crate::Lang;
use crate::change::{Change, Target, preset};
use crate::message::{Info, Message, Names, Presets, Report, Strip};
use cave_home_hub::{Attributes, Home, NewEntity, Refused};
use futures::future::BoxFuture;
use hyper::body::Bytes;
use std::collections::{BTreeMap, VecDeque};
use std::future::pending;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until};

/// How many wishes of different kinds wait for a strip that is busy. Whoever
/// has another one waits until there is room.
const MOST_WAITING: usize = 32;

/// The most a list of effects or palettes has.
const NAMES: usize = 64 * 1024;

/// The most the file with the presets has. All of them with many parts are
/// some hundred kilobytes.
const PRESETS: usize = 1024 * 1024;

/// A connection that lasted this long was a good one.
const GOOD: Duration = Duration::from_secs(60);

/// The strip at one address.
pub struct Device {
    pub address: Address,
    /// Which one of the addresses it is.
    pub place: usize,
    pub home: Home,
    pub language: Lang,
    pub pace: Pace,
    pub places: Arc<Places>,
    pub orders: mpsc::Sender<Order>,
}

/// What the task knows and does.
struct Work {
    device: Device,
    seen: Option<(Info, Strip)>,
    effects: Lesson<Names>,
    palettes: Lesson<Names>,
    presets: Lesson<Presets>,
    entities: BTreeMap<Thing, Entity>,
    waiting: VecDeque<Waiting>,
    /// The question the strip is thinking about.
    asked: Option<BoxFuture<'static, (Errand, Result<Bytes, NoAnswer>)>>,
    line: LineTo,
    line_pause: Duration,
    /// Whether the strip has answered the last time.
    is_here: bool,
    /// Whether it may be gone.
    in_doubt: bool,
    /// When to ask it how it is.
    look_at: Option<Instant>,
    /// How long to wait for a strip that is not there.
    pause: Duration,
    /// What the log has said about it.
    told: Option<Trouble>,
}

/// Something that is learned about a strip once, and again when it changes.
struct Lesson<T> {
    value: T,
    version: Option<String>,
    /// When to ask, `None` if there is nothing new.
    at: Option<Instant>,
    /// Whether there has been an answer, or none that is of use.
    is_tried: bool,
    pause: Duration,
}

/// An entity of the strip in the home.
struct Entity {
    id: String,
    added: NewEntity,
    /// What the home shows of it, `None` while it is not available.
    shown: Option<(String, Attributes)>,
}

/// Something the strip is to do.
struct Waiting {
    thing: Thing,
    task: Task,
    /// Everybody who waits for it.
    answers: Vec<oneshot::Sender<Answer>>,
}

#[derive(Clone, Copy)]
enum Task {
    Change(Change),
    Preset(u8),
}

/// What a question is about.
enum Errand {
    Look,
    Effects,
    Palettes,
    Presets,
    Order(Vec<oneshot::Sender<Answer>>),
}

/// The connection on which the strip tells of changes.
enum LineTo {
    /// Not before this moment.
    Closed(Instant),
    Opening(BoxFuture<'static, Option<Box<Line>>>),
    Open {
        line: Box<Line>,
        since: Instant,
        heard: Instant,
        /// Since when it owes an answer.
        owes: Option<Instant>,
    },
}

/// Why a strip is not in the home.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Trouble {
    Silent,
    Strange,
    /// It is in the home by another address.
    Twice,
}

enum Event {
    Opened(Option<Box<Line>>),
    Said(Option<Bytes>),
    Answered(Errand, Result<Bytes, NoAnswer>),
    Wanted(Order),
    Time,
}

impl<T: Default> Lesson<T> {
    fn new(pause: Duration) -> Self {
        Self {
            value: T::default(),
            version: None,
            at: None,
            is_tried: false,
            pause,
        }
    }

    /// The strip has `version` of it now.
    fn is_now(&mut self, version: String, now: Instant) {
        if self.version.as_ref() != Some(&version) {
            self.version = Some(version);
            self.at = Some(now);
        }
    }

    /// The answer is there. Without one of use it is asked again, later each
    /// time.
    fn learned(&mut self, value: Option<T>, now: Instant, pace: Pace) {
        self.is_tried = true;
        if let Some(value) = value {
            self.value = value;
            self.at = None;
            self.pause = pace.first_pause;
        } else {
            self.at = Some(now + self.pause);
            self.pause = pace.next_pause(self.pause);
        }
    }

    /// The strip was away: it may be another one now.
    fn start_over(&mut self) {
        self.version = None;
        self.at = None;
        self.is_tried = false;
    }
}

impl Device {
    /// Look after the strip until `stopped` says something or is gone, or the
    /// home has stopped.
    pub async fn run(self, mut wishes: mpsc::Receiver<Order>, mut stopped: watch::Receiver<()>) {
        let pace = self.pace;
        let now = Instant::now();
        let mut work = Work {
            device: self,
            seen: None,
            effects: Lesson::new(pace.first_pause),
            palettes: Lesson::new(pace.first_pause),
            presets: Lesson::new(pace.first_pause),
            entities: BTreeMap::new(),
            waiting: VecDeque::new(),
            asked: None,
            line: LineTo::Closed(now),
            line_pause: pace.first_pause,
            is_here: false,
            in_doubt: true,
            look_at: Some(now),
            pause: pace.first_pause,
            told: None,
        };
        tokio::select! {
            biased;
            _ = stopped.changed() => {}
            _ = work.go_on(&mut wishes) => {}
        }
        // It fails if the home has stopped, which shows nothing any more.
        let _ = work.leave();
    }
}

impl Work {
    /// Everything the strip and the home want of each other. It ends when the
    /// home has stopped.
    async fn go_on(&mut self, wishes: &mut mpsc::Receiver<Order>) -> Refused {
        loop {
            self.look_after_line(Instant::now()).await;
            self.ask_next(Instant::now());
            let wake = self.next_moment();
            let has_room = self.waiting.len() < MOST_WAITING;
            // In this order: what the strip has said before it answered is
            // older than the answer.
            let event = tokio::select! {
                biased;
                event = heard(&mut self.line) => event,
                event = answered(&mut self.asked) => event,
                Some(order) = wishes.recv(), if has_room => Event::Wanted(order),
                () = until(wake) => Event::Time,
            };
            let now = Instant::now();
            let done = match event {
                Event::Opened(line) => {
                    self.opened(line, now);
                    Ok(())
                }
                Event::Said(said) => self.said(said, now),
                Event::Answered(errand, answer) => {
                    self.asked = None;
                    self.answered(errand, answer, now)
                }
                Event::Wanted(order) => {
                    self.take(order);
                    Ok(())
                }
                Event::Time => Ok(()),
            };
            if let Err(ended) = done {
                return ended;
            }
        }
    }

    /// Ask the strip the next question, if it has time.
    fn ask_next(&mut self, now: Instant) {
        if self.asked.is_some() {
            return;
        }
        let is_due = |at: Option<Instant>| at.is_some_and(|at| at <= now);
        let (errand, path, body, limit) = if let Some((answers, body)) = self.next_order() {
            let errand = Errand::Order(answers);
            (errand, "/json/state", Some(body), REPORT)
        } else if is_due(self.look_at) {
            self.look_at = None;
            (Errand::Look, "/json/si", None, REPORT)
        } else if self.in_doubt {
            return;
        } else if is_due(self.effects.at) {
            (Errand::Effects, "/json/eff", None, NAMES)
        } else if is_due(self.palettes.at) {
            (Errand::Palettes, "/json/pal", None, NAMES)
        } else if is_due(self.presets.at) {
            (Errand::Presets, "/presets.json", None, PRESETS)
        } else {
            return;
        };
        let answer = self.device.pace.answer;
        let question = Question {
            path,
            body,
            limit,
            // The file with the presets is large for a small computer.
            within: if limit == PRESETS { answer * 3 } else { answer },
        };
        let address = self.device.address.clone();
        self.asked = Some(Box::pin(
            async move { (errand, ask(address, question).await) },
        ));
    }

    /// When there is something to do without anybody saying anything.
    fn next_moment(&self) -> Option<Instant> {
        let mut moments = Vec::new();
        if self.asked.is_none() {
            moments.push(self.look_at);
            if !self.in_doubt {
                moments.extend([self.effects.at, self.palettes.at, self.presets.at]);
            }
        }
        moments.push(match &self.line {
            LineTo::Closed(at) => self.wants_line().then_some(*at),
            LineTo::Opening(_) => None,
            LineTo::Open { heard, owes, .. } => Some(owes.as_ref().map_or_else(
                || *heard + self.device.pace.heartbeat,
                |since| *since + self.device.pace.answer,
            )),
        });
        moments.into_iter().flatten().min()
    }

    /// Whether the strip is there and tells of changes by itself.
    fn wants_line(&self) -> bool {
        let pushes = self.seen.as_ref().is_some_and(|(info, _)| info.pushes);
        self.is_here && pushes
    }

    /// Open the line, and see to it that there is somebody at the other end.
    async fn look_after_line(&mut self, now: Instant) {
        let pace = self.device.pace;
        let wants_line = self.wants_line();
        match &mut self.line {
            LineTo::Closed(at) if wants_line && *at <= now => {
                let opening = Line::open(self.device.address.clone(), pace.answer);
                self.line = LineTo::Opening(Box::pin(opening));
            }
            LineTo::Open {
                owes: Some(since), ..
            } if *since + pace.answer <= now => self.close_line(now),
            LineTo::Open {
                line, heard, owes, ..
            } if owes.is_none() && *heard + pace.heartbeat <= now => {
                *owes = Some(now);
                if !line.ask(pace.answer).await {
                    self.close_line(now);
                }
            }
            _ => {}
        }
    }

    fn opened(&mut self, line: Option<Box<Line>>, now: Instant) {
        let Some(line) = line else {
            self.close_line(now);
            return;
        };
        self.line = LineTo::Open {
            line,
            since: now,
            heard: now,
            owes: None,
        };
    }

    /// The line is gone. The strip need not be: it has only a few of them, and
    /// closes the oldest one when there is another one. So it is asked.
    fn close_line(&mut self, now: Instant) {
        let pace = self.device.pace;
        if let LineTo::Open { since, .. } = &self.line {
            if now.duration_since(*since) >= GOOD {
                self.line_pause = pace.first_pause;
            }
            self.look_at = Some(now);
        }
        self.line = LineTo::Closed(now + self.line_pause);
        self.line_pause = pace.next_pause(self.line_pause);
    }

    /// The strip has said something by itself, or has closed the line.
    fn said(&mut self, said: Option<Bytes>, now: Instant) -> Result<(), Refused> {
        let Some(said) = said else {
            self.close_line(now);
            return Ok(());
        };
        if let LineTo::Open { heard, owes, .. } = &mut self.line {
            *heard = now;
            *owes = None;
        }
        match Message::read(&said) {
            Message::Report(report) => {
                if report.strip.is_some() && !self.in_doubt {
                    // From now on it tells by itself.
                    self.look_at = None;
                }
                self.hear(*report, now)
            }
            _ => Ok(()),
        }
    }

    /// The strip has answered a question, or has not.
    fn answered(
        &mut self,
        errand: Errand,
        answer: Result<Bytes, NoAnswer>,
        now: Instant,
    ) -> Result<(), Refused> {
        let pace = self.device.pace;
        match errand {
            Errand::Look => self.looked(answer, now),
            Errand::Effects => {
                let names = answer.ok().and_then(|text| Names::read(&text));
                self.effects.learned(names, now, pace);
                self.show()
            }
            Errand::Palettes => {
                let names = answer.ok().and_then(|text| Names::read(&text));
                self.palettes.learned(names, now, pace);
                self.show()
            }
            Errand::Presets => {
                let presets = answer.ok().and_then(|text| Presets::read(&text));
                self.presets.learned(presets, now, pace);
                self.show()
            }
            Errand::Order(answers) => self.done(answers, answer, now),
        }
    }

    fn looked(&mut self, answer: Result<Bytes, NoAnswer>, now: Instant) -> Result<(), Refused> {
        let report = match answer.map(|text| Message::read(&text)) {
            Ok(Message::Report(report)) if report.strip.is_some() && report.info.is_some() => {
                *report
            }
            Ok(_) | Err(NoAnswer::Strange) => return self.is_away(Trouble::Strange, now),
            Err(NoAnswer::Silence) => return self.is_away(Trouble::Silent, now),
        };
        self.in_doubt = false;
        self.is_here = true;
        // Until it tells of changes by itself.
        let tells = matches!(self.line, LineTo::Open { .. });
        self.look_at = (!tells).then(|| now + self.device.pace.poll);
        self.hear(report, now)?;
        if self.is_here {
            self.pause = self.device.pace.first_pause;
            if self.told.take().is_some() {
                let address = &self.device.address;
                tracing::info!(target: LOG, "the light strip at {address} is there now");
            }
        }
        Ok(())
    }

    /// The strip has said how it is.
    fn hear(&mut self, report: Report, now: Instant) -> Result<(), Refused> {
        let (known_info, known_strip) = self.seen.take().unzip();
        if let Some(info) = &report.info {
            if known_info
                .as_ref()
                .is_some_and(|known| known.mac != info.mac)
            {
                // Another strip has this address now.
                self.leave()?;
            }
            if !self.device.places.take(&info.mac, self.device.place) {
                return self.goes(Trouble::Twice, now);
            }
            self.effects.is_now(info.effects_version.clone(), now);
            self.palettes.is_now(info.palettes_version.clone(), now);
            let presets = format!("{:?}", info.presets_changed);
            self.presets.is_now(presets, now);
        }
        self.seen = report.info.or(known_info).zip(report.strip.or(known_strip));
        self.show()
    }

    /// Have in the home what the strip has said, as soon as it has said
    /// everything once.
    fn show(&mut self) -> Result<(), Refused> {
        if !(self.effects.is_tried && self.palettes.is_tried && self.presets.is_tried) {
            return Ok(());
        }
        let Some(known) = self
            .seen
            .as_ref()
            .map(|seen| known(seen, &self.effects, &self.palettes, &self.presets))
        else {
            return Ok(());
        };
        let device = &self.device;
        let entities = known.entities(&device.address.to_string(), device.language);
        for (thing, entity) in &mut self.entities {
            if !entities.contains_key(thing) {
                entity.hide(device)?;
            }
        }
        for (thing, entity) in entities {
            let way = Way {
                thing,
                orders: device.orders.clone(),
            };
            let before = self.entities.remove(&thing);
            let mut entity = match before {
                Some(before) if before.added == entity => before,
                before => Entity {
                    id: device.add(&entity, &way)?,
                    added: entity,
                    shown: before.and_then(|before| before.shown),
                },
            };
            let state = known.state(thing);
            if let Some((state, attributes)) = state.as_ref().filter(|_| entity.shown != state) {
                let attributes = attributes.clone();
                device.home.report(&entity.id, state, attributes)?;
                device.places.add(&entity.id, way);
            }
            entity.shown = state;
            self.entities.insert(thing, entity);
        }
        Ok(())
    }

    /// Nobody has answered, or nobody who is a strip. Once is nothing yet.
    fn is_away(&mut self, trouble: Trouble, now: Instant) -> Result<(), Refused> {
        if self.is_here && !self.in_doubt {
            self.in_doubt = true;
            self.look_at = Some(now + self.device.pace.first_pause);
            return Ok(());
        }
        self.goes(trouble, now)
    }

    /// The strip is not in the home until it answers again.
    fn goes(&mut self, trouble: Trouble, now: Instant) -> Result<(), Refused> {
        if self.told != Some(trouble) {
            self.told = Some(trouble);
            let address = &self.device.address;
            match trouble {
                Trouble::Silent => tracing::warn!(
                    target: LOG,
                    "the light strip at {address} does not answer — check that it has power, and \
                     that this is still its address"
                ),
                Trouble::Strange => tracing::warn!(
                    target: LOG,
                    "what answers at {address} does not say what a light strip with WLED says — \
                     check the address"
                ),
                Trouble::Twice => tracing::warn!(
                    target: LOG,
                    "the light strip at {address} is in your home by another address already — \
                     remove one of the two"
                ),
            }
        }
        self.is_here = false;
        self.in_doubt = true;
        self.look_at = Some(now + self.pause);
        self.pause = self.device.pace.next_pause(self.pause);
        self.line = LineTo::Closed(now);
        self.line_pause = self.device.pace.first_pause;
        self.leave()
    }

    /// Nothing of the strip is available, and nobody waits for it any more.
    fn leave(&mut self) -> Result<(), Refused> {
        for waiting in std::mem::take(&mut self.waiting) {
            answer_all(waiting.answers, &Err(NotDone::NoAnswer));
        }
        self.effects.start_over();
        self.palettes.start_over();
        self.presets.start_over();
        // They are added again when it is back: it can be in the home by
        // another address in the meantime.
        let mut entities = std::mem::take(&mut self.entities).into_values();
        let hidden = entities.try_for_each(|mut entity| entity.hide(&self.device));
        // Only now the other address may have it.
        self.device.places.give_up(self.device.place);
        hidden
    }

    /// Somebody wants something.
    fn take(&mut self, order: Order) {
        let Order {
            thing,
            wish,
            answer,
        } = order;
        let is_shown = self
            .entities
            .get(&thing)
            .is_some_and(|entity| entity.shown.is_some());
        let known = self
            .seen
            .as_ref()
            .map(|seen| known(seen, &self.effects, &self.palettes, &self.presets));
        let task = match (known.filter(|_| is_shown), wish) {
            (None, _) => Err(NotDone::NoAnswer),
            (Some(known), Wish::Light(wanted)) => known.change(thing, &wanted).map(Task::Change),
            (Some(known), Wish::Choose(name)) => known.choose(thing, &name).map(Task::Preset),
        };
        let task = match task {
            Ok(task) => task,
            Err(why) => {
                answer_all(vec![answer], &Err(why));
                return;
            }
        };
        // What nobody would see any more is not done; whoever wanted it waits
        // for the one that is.
        let mut answers = Vec::new();
        let before = std::mem::take(&mut self.waiting);
        for mut earlier in before {
            let is_covered = match (&task, &earlier.task) {
                (Task::Change(later), Task::Change(change)) => {
                    earlier.thing == thing && later.covers(change)
                }
                (Task::Preset(_), Task::Preset(_)) => true,
                _ => false,
            };
            if is_covered {
                answers.append(&mut earlier.answers);
            } else {
                self.waiting.push_back(earlier);
            }
        }
        answers.push(answer);
        self.waiting.push_back(Waiting {
            thing,
            task,
            answers,
        });
    }

    /// The next thing the strip is to do, for those who wait for it.
    fn next_order(&mut self) -> Option<(Vec<oneshot::Sender<Answer>>, String)> {
        if self.in_doubt {
            return None;
        }
        let (_, strip) = self.seen.as_ref()?;
        while let Some(waiting) = self.waiting.pop_front() {
            // A lamp that goes on after somebody has given up would do so for
            // no reason that can be seen.
            if waiting.answers.iter().all(oneshot::Sender::is_closed) {
                continue;
            }
            let is_one = strip.parts.len() == 1;
            let body = match (waiting.task, waiting.thing) {
                (Task::Preset(id), _) => preset(id),
                (Task::Change(_), Thing::Part(id)) if !strip.parts.contains_key(&id) => {
                    answer_all(waiting.answers, &Err(NotDone::PartIsGone));
                    continue;
                }
                (Task::Change(change), Thing::Part(id)) => change.body(Target::Part(id), is_one),
                (Task::Change(change), _) => change.body(Target::Strip, is_one),
            };
            return Some((waiting.answers, body.to_string()));
        }
        None
    }

    /// The strip has answered a command, or has not. The home shows what it
    /// says before anybody hears that it is done.
    fn done(
        &mut self,
        answers: Vec<oneshot::Sender<Answer>>,
        answer: Result<Bytes, NoAnswer>,
        now: Instant,
    ) -> Result<(), Refused> {
        let (said, shown) = match answer.map(|text| Message::read(&text)) {
            Ok(Message::Report(report)) => (Ok(()), self.hear(*report, now)),
            other => {
                // How it is now has to be asked.
                self.look_at = Some(now);
                let said = match other {
                    Ok(Message::Done) => Ok(()),
                    Ok(_) | Err(NoAnswer::Strange) => Err(NotDone::NotTaken),
                    Err(NoAnswer::Silence) => {
                        self.in_doubt = true;
                        Err(NotDone::NoAnswer)
                    }
                };
                (said, Ok(()))
            }
        };
        answer_all(answers, &said);
        shown
    }
}

impl Device {
    fn add(&self, entity: &NewEntity, way: &Way) -> Result<String, Refused> {
        // The home has no service for a choice; that of the adapter goes
        // there by itself.
        let is_light = matches!(way.thing, Thing::Strip | Thing::Part(_));
        let control = is_light.then(|| Arc::new(way.clone()) as _);
        self.home.add_entity(entity.clone(), control)
    }
}

impl Entity {
    /// Have it in the home as something that is not there.
    fn hide(&mut self, device: &Device) -> Result<(), Refused> {
        if self.shown.take().is_some() {
            device.places.remove(&self.id);
            device.home.set_available(&self.id, false)?;
        }
        Ok(())
    }
}

/// Everything a strip has said.
const fn known<'a>(
    (info, strip): &'a (Info, Strip),
    effects: &'a Lesson<Names>,
    palettes: &'a Lesson<Names>,
    presets: &'a Lesson<Presets>,
) -> Known<'a> {
    Known {
        info,
        strip,
        effects: &effects.value,
        palettes: &palettes.value,
        presets: &presets.value,
    }
}

fn answer_all(answers: Vec<oneshot::Sender<Answer>>, answer: &Answer) {
    for one in answers {
        // Nobody may be waiting any more.
        let _ = one.send(answer.clone());
    }
}

/// What comes over the line, for ever nothing if there is none.
async fn heard(line: &mut LineTo) -> Event {
    match line {
        LineTo::Closed(_) => pending().await,
        LineTo::Opening(opening) => Event::Opened(opening.await),
        LineTo::Open { line, .. } => Event::Said(line.next().await),
    }
}

/// The answer to the question that is on its way, if there is one.
async fn answered(
    asked: &mut Option<BoxFuture<'static, (Errand, Result<Bytes, NoAnswer>)>>,
) -> Event {
    match asked {
        Some(asked) => {
            let (errand, answer) = asked.await;
            Event::Answered(errand, answer)
        }
        None => pending().await,
    }
}

/// Wait until `moment`, for ever if there is none.
async fn until(moment: Option<Instant>) {
    match moment {
        Some(moment) => sleep_until(moment).await,
        None => pending().await,
    }
}
