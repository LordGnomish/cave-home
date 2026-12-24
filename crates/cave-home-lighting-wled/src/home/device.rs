// SPDX-License-Identifier: Apache-2.0
//! One strip, from the first question to the end of the adapter.
//!
//! One task does everything for a strip: a small computer on the wall takes
//! one question at a time. What somebody wants comes before what the home
//! wants to know, unless there is a doubt that the strip is there at all.

use super::entities::{Known, Thing};
use super::orders::{Answer, NotDone, Order, Task, Way};
use super::way::{Again, Line, NoAnswer, Question, REPORT, ask};
use super::{Address, LOG, Pace, Places};
use crate::Lang;
use crate::change::Target;
use crate::message::{Abilities, Info, Message, Names, Presets, Report, Strip};
use crate::white::Wiring;
use cave_home_hub::{Attributes, Home, NewEntity, OwnEntity, Refused};
use futures::future::BoxFuture;
use hyper::body::Bytes;
use serde_json::json;
use std::collections::{BTreeMap, VecDeque};
use std::future::pending;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until};

/// The most a list of effects or palettes has.
const NAMES: usize = 64 * 1024;

/// The most the file with the presets has. All of them with many parts are
/// some hundred kilobytes.
const PRESETS: usize = 1024 * 1024;

/// The most the configuration has.
const CONFIG: usize = 64 * 1024;

/// What a strip can do that is asked for its wiring.
const EVERYTHING: Abilities = Abilities {
    color: true,
    white: true,
    temperature: true,
};

/// The moment at which a strip has started is not exact: it counts whole seconds,
/// and a message takes its time.
const ABOUT: Duration = Duration::from_secs(2);

/// A connection that lasted this long was a good one.
const GOOD: Duration = Duration::from_secs(60);

/// After so many messages on the line, one behind the other, it is the turn of
/// whatever else there is to do. A strip says something about once a second.
const IN_A_ROW: usize = 8;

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
    /// When the strip has started, as far as it has said that.
    started: Option<Instant>,
    effects: Lesson<Names>,
    palettes: Lesson<Names>,
    presets: Lesson<Presets>,
    /// How its lights are connected, for a strip that can do everything. There is
    /// nothing in it if the strip does not say that.
    wiring: Lesson<Option<Wiring>>,
    entities: BTreeMap<Thing, Entity>,
    waiting: VecDeque<Waiting>,
    /// The question the strip is thinking about.
    asked: Option<Asked>,
    line: LineTo,
    line_pause: Duration,
    /// How much has come over it, one thing behind the other.
    in_a_row: usize,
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
    own: OwnEntity,
    added: NewEntity,
    /// What the home shows of it, `None` while it is not available.
    shown: Option<(String, Attributes)>,
}

/// Something the strip is to do.
struct Waiting {
    task: Task,
    /// Everybody who waits for it.
    answers: Vec<oneshot::Sender<Answer>>,
}

/// A question that is on its way.
struct Asked {
    errand: Errand,
    answer: BoxFuture<'static, Result<Bytes, NoAnswer>>,
}

/// What a question is about.
enum Errand {
    Look,
    Effects,
    Palettes,
    Presets,
    Wiring,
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
        /// When it is to be asked how it is, if it says nothing until then.
        ask_at: Instant,
        /// Since when it owes an answer.
        owes: Option<Instant>,
        /// Whether it had no memory for what it wanted to say last.
        is_busy: bool,
    },
}

/// Why a strip is not in the home.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Trouble {
    Silent,
    Busy,
    Strange,
    /// It is in the home by another address.
    Twice,
}

enum Event {
    Opened(Option<Box<Line>>),
    Said(Option<Bytes>),
    Answered(Result<Bytes, NoAnswer>),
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

    /// Since when it is to be asked for, if it is.
    fn due(&self, now: Instant) -> Option<Instant> {
        self.at.filter(|at| *at <= now)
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

    /// It may be another one, whatever the strip calls it.
    fn again(&mut self) {
        self.version = None;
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
        let mut work = Work::new(self, Instant::now());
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
    /// Nothing is known about the strip yet.
    fn new(device: Device, now: Instant) -> Self {
        let pause = device.pace.first_pause;
        Self {
            device,
            seen: None,
            started: None,
            effects: Lesson::new(pause),
            palettes: Lesson::new(pause),
            presets: Lesson::new(pause),
            wiring: Lesson::new(pause),
            entities: BTreeMap::new(),
            waiting: VecDeque::new(),
            asked: None,
            line: LineTo::Closed(now),
            line_pause: pause,
            in_a_row: 0,
            is_here: false,
            in_doubt: true,
            look_at: Some(now),
            pause,
            told: None,
        }
    }

    /// Everything the strip and the home want of each other. It ends when the
    /// home has stopped.
    async fn go_on(&mut self, wishes: &mut mpsc::Receiver<Order>) -> Refused {
        loop {
            if let Err(ended) = self.step(wishes).await {
                return ended;
            }
        }
    }

    /// Wait for the next thing that happens, and do what is to be done then.
    async fn step(&mut self, wishes: &mut mpsc::Receiver<Order>) -> Result<(), Refused> {
        self.look_after_line(Instant::now()).await;
        self.ask_next(Instant::now());
        let wake = self.next_moment();
        let mut is_their_turn = false;
        let said = heard(&mut self.line);
        let others = async {
            is_their_turn = true;
            tokio::select! {
                biased;
                event = answered(&mut self.asked) => event,
                Some(order) = wishes.recv() => Event::Wanted(order),
                () = until(wake) => Event::Time,
            }
        };
        let event = if self.in_a_row < IN_A_ROW {
            // What the strip has said before it answered is older than the
            // answer.
            tokio::select! { biased; event = said => event, event = others => event }
        } else {
            tokio::select! { biased; event = others => event, event = said => event }
        };
        self.in_a_row = if is_their_turn { 0 } else { self.in_a_row + 1 };
        let now = Instant::now();
        match event {
            Event::Opened(line) => {
                self.opened(line, now);
                Ok(())
            }
            Event::Said(said) => self.said(said, now),
            Event::Answered(answer) => match self.asked.take() {
                Some(asked) => self.answered(asked.errand, answer, now),
                None => Ok(()),
            },
            Event::Wanted(order) => {
                self.take(order);
                self.make_way(now);
                Ok(())
            }
            Event::Time => Ok(()),
        }
    }

    /// Ask the strip the next question, if it has time.
    fn ask_next(&mut self, now: Instant) {
        if self.asked.is_some() {
            return;
        }
        let answer = self.device.pace.answer;
        let next = if let Some((answers, body, again)) = self.next_order() {
            let question = Question {
                path: "/json/state",
                body: Some(body.into()),
                limit: REPORT,
                within: answer,
                again,
            };
            Some((Errand::Order(answers), question))
        } else if self.look_at.is_some_and(|at| at <= now) {
            self.look_at = None;
            let question = Question {
                path: "/json/si",
                body: None,
                limit: REPORT,
                within: answer,
                again: Again::Lost,
            };
            Some((Errand::Look, question))
        } else {
            self.next_list(now)
        };
        let address = self.device.address.clone();
        self.asked = next.map(|(errand, question)| Asked {
            errand,
            answer: Box::pin(ask(address, question, self.device.pace.again)),
        });
    }

    /// The list the strip is to be asked for, unless there is a doubt that it is
    /// there.
    fn next_list(&self, now: Instant) -> Option<(Errand, Question)> {
        let answer = self.device.pace.answer;
        let effects = ("/json/eff", NAMES, answer);
        let palettes = ("/json/pal", NAMES, answer);
        // It is large for a small computer.
        let presets = ("/presets.json", PRESETS, answer * 3);
        let wiring = ("/json/cfg", CONFIG, answer);
        let lists = [
            (self.effects.due(now), Errand::Effects, effects),
            (self.palettes.due(now), Errand::Palettes, palettes),
            (self.presets.due(now), Errand::Presets, presets),
            (self.wiring.due(now), Errand::Wiring, wiring),
        ];
        // The one that waits longest: one that hangs again and again holds up none
        // that nobody has asked for yet.
        let due = lists.into_iter().filter(|(since, ..)| since.is_some());
        let first = due.min_by_key(|(since, ..)| *since);
        let (_, errand, (path, limit, within)) = first.filter(|_| !self.in_doubt)?;
        let question = Question {
            path,
            body: None,
            limit,
            within,
            // It is asked for later, and nobody waits for it.
            again: Again::Never,
        };
        Some((errand, question))
    }

    /// Somebody wants something: a question of the home is given up for that, and
    /// comes again behind it. The answer to a command says how the strip is, too.
    fn make_way(&mut self, now: Instant) {
        if self.waiting.is_empty() || self.in_doubt {
            return;
        }
        let at = match self.asked.as_ref().map(|asked| &asked.errand) {
            None | Some(Errand::Order(_)) => return,
            Some(Errand::Look) => &mut self.look_at,
            Some(Errand::Effects) => &mut self.effects.at,
            Some(Errand::Palettes) => &mut self.palettes.at,
            Some(Errand::Presets) => &mut self.presets.at,
            Some(Errand::Wiring) => &mut self.wiring.at,
        };
        *at = Some(now);
        self.asked = None;
    }

    /// When there is something to do without anybody saying anything.
    fn next_moment(&self) -> Option<Instant> {
        let mut moments = Vec::new();
        if self.asked.is_none() {
            moments.push(self.look_at);
            if !self.in_doubt {
                let lists = [self.effects.at, self.palettes.at, self.presets.at];
                moments.extend(lists);
                moments.push(self.wiring.at);
            }
        }
        moments.push(match &self.line {
            LineTo::Closed(at) => self.wants_line().then_some(*at),
            LineTo::Opening(_) => None,
            LineTo::Open { ask_at, owes, .. } => {
                Some(owes.map_or(*ask_at, |since| since + self.device.pace.answer))
            }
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
                line, ask_at, owes, ..
            } if owes.is_none() && *ask_at <= now => {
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
            ask_at: now + self.device.pace.heartbeat,
            owes: None,
            is_busy: false,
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
        let said = Message::read(&said);
        if let LineTo::Open {
            ask_at,
            owes,
            is_busy,
            ..
        } = &mut self.line
        {
            let pace = self.device.pace;
            // It wanted to say something, and has more memory a moment later. One
            // that stays like that is not asked all the time.
            let was_busy = std::mem::replace(is_busy, said == Message::Busy);
            let pause = if *is_busy && !was_busy {
                pace.again[0]
            } else {
                pace.heartbeat
            };
            *ask_at = now + pause;
            *owes = None;
        }
        match said {
            Message::Report(report) => self.hear(*report, now),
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
                let info = self.seen.as_ref().map(|(info, _)| info);
                let names = names.zip(info).map(|(names, info)| info.palettes(names));
                self.palettes.learned(names, now, pace);
                self.show()
            }
            Errand::Presets => {
                let presets = answer.ok().and_then(|text| Presets::read(&text));
                self.presets.learned(presets, now, pace);
                self.show()
            }
            Errand::Wiring => {
                let wiring = match answer {
                    Ok(text) => Some(Wiring::read(&text)),
                    // It has no such page, and is not asked for it all the time.
                    Err(NoAnswer::Strange) => Some(None),
                    Err(_) => None,
                };
                self.wiring.learned(wiring, now, pace);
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
            Err(NoAnswer::Busy) => return self.is_away(Trouble::Busy, now),
            Err(NoAnswer::Nobody | NoAnswer::Silence) => {
                return self.is_away(Trouble::Silent, now);
            }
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
                self.entities.clear();
            }
            if !self.device.places.take(&info.mac, self.device.place) {
                return self.goes(Trouble::Twice, now);
            }
            // It can have other software or other files after a start, and does
            // not always know the date of them.
            let running = info
                .uptime
                .map(|seconds| Duration::from_secs(seconds.into()));
            let started = running.and_then(|running| now.checked_sub(running));
            let before = std::mem::replace(&mut self.started, started);
            if before
                .zip(started)
                .is_some_and(|(before, started)| started > before + ABOUT)
            {
                self.effects.again();
                self.palettes.again();
                self.presets.again();
                self.wiring.again();
            }
            self.effects.is_now(info.effects_version.clone(), now);
            self.palettes.is_now(info.palettes_version.clone(), now);
            let presets = format!("{:?}", info.presets_changed);
            self.presets.is_now(presets, now);
        }
        let strip = match (report.strip, known_strip) {
            (Some(strip), Some(known)) if !strip.is_whole => Some(Strip {
                on: strip.on,
                brightness: strip.brightness,
                ..known
            }),
            (strip, known) => strip.or(known),
        };
        self.seen = report.info.or(known_info).zip(strip);
        if let Some((info, strip)) = &self.seen {
            let each = strip.parts.keys().map(|id| info.abilities(strip, *id));
            let each: Vec<Abilities> = each.collect();
            if each.contains(&EVERYTHING) {
                let version = format!("{each:?} {:?}", info.abilities_of_all());
                self.wiring.is_now(version, now);
            }
        }
        self.show()
    }

    /// Have in the home what the strip has said, as soon as it has said
    /// everything once.
    fn show(&mut self) -> Result<(), Refused> {
        let lists = self.effects.is_tried && self.palettes.is_tried && self.presets.is_tried;
        if !lists || (self.wiring.version.is_some() && !self.wiring.is_tried) {
            return Ok(());
        }
        let Some(known) = known(
            self.seen.as_ref(),
            &self.effects,
            &self.palettes,
            &self.presets,
            &self.wiring,
        ) else {
            return Ok(());
        };
        let device = &self.device;
        let entities = known.entities(&device.address.authority(), device.language);
        for (thing, entity) in &mut self.entities {
            if !entities.contains_key(thing) {
                entity.hide()?;
            }
        }
        let things: Vec<Thing> = entities.keys().copied().collect();
        for (thing, entity) in entities {
            let before = self.entities.remove(&thing);
            let entity = match before {
                Some(before) if before.added == entity || before.is_removed() => before,
                before => Entity {
                    own: device.add(&entity, thing)?,
                    added: entity,
                    shown: before.and_then(|before| before.shown),
                },
            };
            self.entities.insert(thing, entity);
        }
        // The light for the whole strip names those of its parts, and knows them
        // when all of them are there.
        let parts = things
            .iter()
            .filter(|thing| matches!(thing, Thing::Part(_)));
        let parts = parts.filter_map(|part| self.entities.get(part)?.own.id());
        let parts: Vec<String> = parts.collect();
        for thing in things {
            let Some(entity) = self.entities.get_mut(&thing) else {
                continue;
            };
            let mut state = known.state(thing);
            if let Some((_, attributes)) = state.as_mut().filter(|_| thing == Thing::Strip) {
                attributes.insert("group_entities".to_owned(), json!(parts));
            }
            if let Some((state, attributes)) = state.as_ref().filter(|_| entity.shown != state) {
                unless_stopped(entity.own.report(state, attributes.clone()))?;
            }
            entity.shown = state;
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
                Trouble::Busy => tracing::warn!(
                    target: LOG,
                    "the light strip at {address} is too busy to answer — if that does not end by \
                     itself, take its power for a moment"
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
        self.started = None;
        self.effects.start_over();
        self.palettes.start_over();
        self.presets.start_over();
        self.wiring.start_over();
        let mut entities = self.entities.values_mut();
        let hidden = entities.try_for_each(Entity::hide);
        // They are added again when it is back: it can be in the home by
        // another address in the meantime.
        self.entities.retain(|_, entity| entity.is_removed());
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
        let known = known(
            self.seen.as_ref(),
            &self.effects,
            &self.palettes,
            &self.presets,
            &self.wiring,
        );
        let known = known.filter(|_| is_shown);
        let task = known.map_or(Err(NotDone::NoAnswer), |known| known.task(thing, &wish));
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
            if task.covers(&earlier.task) {
                answers.append(&mut earlier.answers);
            } else {
                self.waiting.push_back(earlier);
            }
        }
        answers.push(answer);
        self.waiting.push_back(Waiting { task, answers });
    }

    /// The next thing the strip is to do, for those who wait for it, and when it
    /// may be told once more.
    fn next_order(&mut self) -> Option<(Vec<oneshot::Sender<Answer>>, String, Again)> {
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
            let Waiting { task, answers } = waiting;
            if let Task::Change(Target::Part(id), _) = task {
                if !strip.parts.contains_key(&id) {
                    answer_all(answers, &Err(NotDone::PartIsGone));
                    continue;
                }
            }
            let body = task.body(strip.parts.len() == 1).to_string();
            return Some((answers, body, task.again()));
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
                    Err(NoAnswer::Busy) => Err(NotDone::Busy),
                    Err(NoAnswer::Nobody | NoAnswer::Silence) => {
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
    fn add(&self, entity: &NewEntity, thing: Thing) -> Result<OwnEntity, Refused> {
        let orders = self.orders.clone();
        let way = Way { thing, orders };
        self.places.add(&entity.unique_id, way.clone());
        self.home.add(entity.clone(), Some(Arc::new(way)))
    }
}

impl Entity {
    /// Have it in the home as something that is not there.
    fn hide(&mut self) -> Result<(), Refused> {
        if self.shown.take().is_some() {
            unless_stopped(self.own.set_available(false))?;
        }
        Ok(())
    }

    /// Whether somebody has removed it from the home. It stays away then until
    /// the home starts again.
    fn is_removed(&self) -> bool {
        self.own.id().is_none()
    }
}

/// An error only if the home has stopped. Anything else is about one entity that
/// somebody has removed, and the others stay as they are.
fn unless_stopped(told: Result<(), Refused>) -> Result<(), Refused> {
    told.or_else(|refused| match refused {
        Refused::Stopped => Err(refused),
        _ => Ok(()),
    })
}

/// Everything a strip has said, if it has said something.
fn known<'a>(
    seen: Option<&'a (Info, Strip)>,
    effects: &'a Lesson<Names>,
    palettes: &'a Lesson<Names>,
    presets: &'a Lesson<Presets>,
    wiring: &'a Lesson<Option<Wiring>>,
) -> Option<Known<'a>> {
    let (info, strip) = seen?;
    Some(Known {
        info,
        strip,
        effects: &effects.value,
        palettes: &palettes.value,
        presets: &presets.value,
        wiring: wiring.value.as_ref(),
    })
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
async fn answered(asked: &mut Option<Asked>) -> Event {
    match asked {
        Some(asked) => Event::Answered((&mut asked.answer).await),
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

/// The rules by the clock, at moments that the test chooses. What a strip and a
/// home make of them together is in `tests/home`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::orders::Wish;
    use cave_home_hub::{Command, Event, HomeConfig};
    use futures::SinkExt;
    use parking_lot::Mutex;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message::Text;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const MAC: &str = "00005e005301";

    /// A strip in a home of its own, with a task that nobody has started.
    struct Bench {
        work: Work,
        wishes: mpsc::Receiver<Order>,
        folder: PathBuf,
    }

    impl Bench {
        fn new(address: Address) -> Result<Self, Box<dyn std::error::Error>> {
            /// Tells the folders of one test process apart.
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-wled-device-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&folder);
            let data_dir = folder.clone();
            let (orders, wishes) = mpsc::channel(1);
            let device = Device {
                address,
                place: 0,
                home: Home::start(HomeConfig { data_dir })?,
                language: Lang::En,
                pace: Pace::default(),
                places: Arc::default(),
                orders,
            };
            Ok(Self {
                work: Work::new(device, Instant::now()),
                wishes,
                folder,
            })
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    /// What a strip says that is well.
    fn well() -> Bytes {
        let part = json!({ "id": 0, "start": 0, "stop": 60, "on": true });
        let state = json!({ "on": true, "bri": 9, "seg": [part] });
        let info = json!({ "mac": MAC, "name": "Shelf" });
        let report = json!({ "state": state, "info": info });
        report.to_string().into()
    }

    /// The time from `now` to `moment`, in seconds.
    fn after(now: Instant, moment: Option<Instant>) -> Option<u64> {
        Some(moment?.duration_since(now).as_secs())
    }

    #[tokio::test]
    async fn a_strip_that_was_back_is_asked_soon_when_it_is_gone_again() -> TestResult {
        let mut bench = Bench::new("192.0.2.10".parse()?)?;
        let (work, now) = (&mut bench.work, Instant::now());
        for pause in [1, 2, 4, 8, 16, 30, 30] {
            work.looked(Err(NoAnswer::Nobody), now)?;
            assert_eq!(after(now, work.look_at), Some(pause));
        }
        work.looked(Ok(well()), now)?;
        assert!(work.is_here);
        // Once is nothing yet.
        for pause in [1, 1, 2, 4] {
            work.looked(Err(NoAnswer::Nobody), now)?;
            assert_eq!(after(now, work.look_at), Some(pause));
        }
        Ok(())
    }

    /// A strip counts whole seconds, and what it says can take a moment.
    #[tokio::test]
    async fn a_strip_that_is_slow_has_not_started_again() -> TestResult {
        let mut bench = Bench::new("192.0.2.10".parse()?)?;
        let (work, start) = (&mut bench.work, Instant::now());
        let said = |seconds: u32| {
            let state = json!({ "on": true, "bri": 9, "seg": [{ "id": 0 }] });
            let info = json!({ "mac": MAC, "uptime": seconds });
            Ok(json!({ "state": state, "info": info }).to_string().into())
        };
        work.looked(said(100), start)?;
        // The milliseconds since then, how long it has been running, and whether
        // it has started again.
        for (after, seconds, expected) in [
            (1000, 101, false),
            (4900, 103, false),
            (5000, 105, false),
            (8100, 106, true),
            (8200, 106, false),
            (9000, 1, true),
            (10_000, 2, false),
        ] {
            let now = start + Duration::from_millis(after);
            work.effects
                .learned(Some(Names::default()), now, Pace::default());
            work.looked(said(seconds), now)?;
            assert_eq!(work.effects.at, expected.then_some(now), "{after}");
        }
        Ok(())
    }

    /// One that has no such page is not asked for it all the time.
    #[tokio::test]
    async fn a_strip_need_not_say_how_it_is_connected() -> TestResult {
        let mut bench = Bench::new("192.0.2.10".parse()?)?;
        let (work, now) = (&mut bench.work, Instant::now());
        for (answer, pause) in [
            (Err(NoAnswer::Strange), None),
            (Ok("no such page".into()), None),
            (Err(NoAnswer::Busy), Some(1)),
            (Err(NoAnswer::Silence), Some(2)),
        ] {
            work.answered(Errand::Wiring, answer, now)?;
            assert_eq!(after(now, work.wiring.at), pause);
            assert!(work.wiring.is_tried);
        }
        Ok(())
    }

    /// Until it comes. After that the next one has short pauses again.
    #[test]
    fn a_list_that_does_not_come_is_asked_for_less_and_less() {
        let (pace, now) = (Pace::default(), Instant::now());
        let mut list = Lesson::<Names>::new(pace.first_pause);
        let pauses = [false, false, false, true, false].map(|comes| {
            list.learned(comes.then(Names::default), now, pace);
            after(now, list.at)
        });
        assert_eq!(pauses, [Some(1), Some(2), Some(4), None, Some(1)]);
    }

    /// A list takes its time, and whether the strip is there is to be clear soon.
    #[tokio::test]
    async fn a_list_waits_while_nobody_knows_whether_the_strip_is_there() -> TestResult {
        let mut bench = Bench::new("192.0.2.10".parse()?)?;
        let (work, now) = (&mut bench.work, Instant::now());
        work.looked(Ok(well()), now)?;
        assert!(work.next_list(now).is_some());
        work.looked(Err(NoAnswer::Silence), now)?;
        assert!(work.next_list(now).is_none());
        Ok(())
    }

    /// The line is opened again after pauses that grow, unless it was a good one
    /// or the strip was gone in the meantime.
    #[tokio::test]
    async fn a_line_that_was_good_is_opened_again_soon() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address: Address = listener.local_addr()?.to_string().parse()?;
        let strip = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let _ = tokio_tungstenite::accept_async(stream).await;
            }
        });
        let mut bench = Bench::new(address.clone())?;
        let (work, now) = (&mut bench.work, Instant::now());
        let patience = Duration::from_secs(30);
        for (lasts, pause) in [(0, 1), (1, 2), (59, 4), (60, 1), (0, 2), (0, 4)] {
            let line = Line::open(address.clone(), patience).await;
            work.opened(Some(line.ok_or("no line")?), now);
            let end = now + Duration::from_secs(lasts);
            work.close_line(end);
            let LineTo::Closed(at) = work.line else {
                return Err("it is open".into());
            };
            assert_eq!(after(end, Some(at)), Some(pause), "{lasts}");
            // The strip need not be gone.
            assert_eq!(work.look_at, Some(end));
        }
        work.goes(Trouble::Silent, now)?;
        work.close_line(now);
        let LineTo::Closed(at) = work.line else {
            return Err("it is open".into());
        };
        assert_eq!(after(now, Some(at)), Some(1));
        strip.abort();
        Ok(())
    }

    /// The strip has a lot to say, all of it at once.
    #[tokio::test]
    async fn a_wish_is_heard_while_the_strip_talks() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address: Address = listener.local_addr()?.to_string().parse()?;
        let strip = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.ok()?;
            let mut line = tokio_tungstenite::accept_async(stream).await.ok()?;
            for _ in 0..100 {
                line.feed(Text("{}".to_owned())).await.ok()?;
            }
            line.flush().await.ok()?;
            Some(line)
        });
        let mut bench = Bench::new(address.clone())?;
        let Bench { work, wishes, .. } = &mut bench;
        let line = Line::open(address, Duration::from_secs(30)).await;
        let _open = strip.await?.ok_or("no strip")?;
        work.opened(Some(line.ok_or("no line")?), Instant::now());
        work.look_at = None;
        let (answer, mut answered) = oneshot::channel();
        let order = Order {
            thing: Thing::Strip,
            wish: Wish::Command(Command::OFF),
            answer,
        };
        work.device.orders.send(order).await?;
        for _ in 0..20 {
            work.step(wishes).await?;
        }
        // Nobody knows the strip yet.
        assert_eq!(answered.try_recv()?, Err(NotDone::NoAnswer));
        Ok(())
    }

    /// Whoever has the other address of the strip has it in the home as soon as
    /// this one gives it up, and must not find it hidden afterwards.
    #[tokio::test]
    async fn nothing_is_given_up_before_it_is_hidden() -> TestResult {
        let mut bench = Bench::new("192.0.2.10".parse()?)?;
        let (work, now) = (&mut bench.work, Instant::now());
        work.effects.is_tried = true;
        work.palettes.is_tried = true;
        work.presets.is_tried = true;
        work.looked(Ok(well()), now)?;
        let (home, places) = (work.device.home.clone(), work.device.places.clone());
        assert!(home.states().is_state("light.shelf", "on"));
        let free_when_hidden = Arc::new(Mutex::new(Vec::new()));
        let _listening = {
            let (free, places) = (free_when_hidden.clone(), places.clone());
            home.bus().async_listen_dyn(
                "state_changed",
                Arc::new(move |event: &Event| {
                    if event.data["new_state"]["state"] == json!("unavailable") {
                        free.lock().push(places.take(MAC, 1));
                    }
                }),
            )
        };
        work.goes(Trouble::Silent, now)?;
        // The light, its speed and its intensity.
        assert_eq!(*free_when_hidden.lock(), [false; 3]);
        assert!(places.take(MAC, 1));
        Ok(())
    }
}
