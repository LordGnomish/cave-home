// SPDX-License-Identifier: Apache-2.0
//! What somebody in the home wants of a motor, and what comes of it.
//!
//! The box answers an order with an id, and tells later under that id how it
//! goes on. Whoever has given the order waits for that for a moment: a motor
//! that is locked, or has something in its way, says so at once. A motor that
//! runs is not waited for, because an awning takes a minute, and a rule has
//! something else to do in that time. What fails later is in the home as a
//! problem of the device.

use super::Pace;
use super::failures::Failure;
use super::line::{Failed, Line};
use super::said::{Device, Progress};
use super::things::{self, Order, Part, Way, Wish};
use crate::shown::now;
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use tokio::sync::{Mutex as Turn, Notify, Semaphore, oneshot};
use tokio::time::{Instant, sleep, timeout};

/// How many orders are remembered whose id nobody knows yet: the news can be
/// faster than the answer to an order.
const EARLY: usize = 32;

/// How many orders the box gets at the same time. It is a small computer, and
/// says so when they are too many.
const TOGETHER: usize = 4;

const AWAY: &str = "your Somfy box does not answer at the moment";

/// What the connection and the ways to the devices share.
pub struct Shared {
    pub pace: Pace,
    /// The way to the box, `None` while it is away.
    line: Mutex<Option<Arc<Line>>>,
    /// The devices by their addresses, as they were last.
    pub devices: Mutex<BTreeMap<String, Device>>,
    pub runs: Mutex<Runs>,
    /// Told when there is something to show or to ask for.
    pub news: Notify,
    /// What the household says of its devices, by their names in the app.
    wishes: BTreeMap<String, Wish>,
    /// The orders for one motor go out one after the other, in the order in
    /// which they come. Those for others do not wait for them.
    turns: Mutex<HashMap<String, Arc<Turn<()>>>>,
    /// So many go out at the same time, besides those that stop something.
    room: Semaphore,
}

/// What the box does because of the home.
#[derive(Default)]
pub struct Runs {
    /// By the id the box has given it.
    going: HashMap<String, Run>,
    /// How those go on that nobody knows yet.
    early: VecDeque<(String, Progress)>,
    /// The number of the last order for each device, and for its slats. An older
    /// one that has not gone out yet is not to go out any more.
    last: HashMap<(String, bool), u64>,
    count: u64,
    /// Why the last order for a device came to nothing, and where it was to go.
    problems: HashMap<String, (String, Option<u8>)>,
    /// When the button of a device was pressed last.
    pressed: HashMap<String, String>,
}

struct Run {
    device: String,
    part: Part,
    number: u64,
    way: Option<Way>,
    goal: Option<u8>,
    since: Instant,
    /// For whoever has given the order.
    tell: Option<oneshot::Sender<Result<(), String>>>,
}

/// Whether an order is for the slats alone.
const fn is_of_slats(part: Part) -> bool {
    matches!(part, Part::Slats(_))
}

impl Runs {
    /// Somebody wants something of a `part` of `device`. Returns the number of
    /// the order.
    fn wanted(&mut self, device: &str, part: Part) -> u64 {
        self.count += 1;
        let of_slats = is_of_slats(part);
        self.last.insert((device.to_owned(), of_slats), self.count);
        if part == Part::All {
            self.last.insert((device.to_owned(), true), self.count);
        }
        self.count
    }

    fn is_last(&self, device: &str, part: Part, number: u64) -> bool {
        let last = self.last.get(&(device.to_owned(), is_of_slats(part)));
        last == Some(&number)
    }

    /// The last order that brings all of `device` somewhere, if the motor is
    /// still at it: where that is in the words of the box, and which way.
    fn is_on_its_way(&self, device: &str) -> Option<(Option<u8>, Option<Way>)> {
        self.going.values().find_map(|run| match run.part {
            Part::Whole(to)
                if run.device == device && self.is_last(device, run.part, run.number) =>
            {
                Some((to, run.way))
            }
            _ => None,
        })
    }

    /// The box does something under this id from now on.
    fn begin(&mut self, id: &str, run: Run) {
        let early = self.early.iter().position(|(one, _)| one == id);
        let early = early.and_then(|place| self.early.remove(place));
        self.going.insert(id.to_owned(), run);
        if let Some((_, progress)) = early {
            self.goes_on(id, progress);
        }
    }

    /// The box says how something goes on. Returns the device and why it came
    /// to nothing, if that is so and nobody waits for the answer any more.
    pub fn goes_on(&mut self, id: &str, progress: Progress) -> Option<(String, String)> {
        if progress == Progress::Waiting {
            return None;
        }
        if !self.going.contains_key(id) {
            self.early.retain(|(early, _)| early != id);
            self.early.truncate(EARLY - 1);
            self.early.push_front((id.to_owned(), progress));
            return None;
        }
        let result = match &progress {
            Progress::Waiting | Progress::Running => {
                if let Some(tell) = self.going.get_mut(id).and_then(|run| run.tell.take()) {
                    let _ = tell.send(Ok(()));
                }
                return None;
            }
            Progress::Done => Ok(()),
            Progress::Failed(code, word) => match Failure::of(*code, word) {
                Failure::Overtaken => Ok(()),
                Failure::Because(why) => Err(why),
            },
        };
        let run = self.going.remove(id)?;
        // The end of an older order says nothing about the last one.
        if self.is_last(&run.device, run.part, run.number) {
            match &result {
                Ok(()) => drop(self.problems.remove(&run.device)),
                Err(why) => drop(
                    self.problems
                        .insert(run.device.clone(), (why.clone(), run.goal)),
                ),
            }
        }
        let why = result.clone().err();
        let is_heard = run.tell.is_some_and(|tell| tell.send(result).is_ok());
        why.filter(|_| !is_heard).map(|why| (run.device, why))
    }

    /// Which way `device` goes because of the last order.
    pub fn way(&self, device: &str) -> Option<Way> {
        let mut going = self.going.values();
        going
            .find(|run| run.device == device && self.is_last(device, run.part, run.number))
            .and_then(|run| run.way)
    }

    pub fn problem(&self, device: &str) -> Option<String> {
        self.problems.get(device).map(|(why, _)| why.clone())
    }

    /// `device` is somewhere, and `is_at` says whether that is a place. A
    /// problem is none any more when that is where it was to go, whoever has
    /// brought it there.
    pub fn is_somewhere(&mut self, device: &str, is_at: impl Fn(u8) -> bool) {
        let problem = self.problems.get(device);
        if problem.and_then(|(_, goal)| *goal).is_some_and(is_at) {
            self.problems.remove(device);
        }
    }

    pub fn pressed(&self, device: &str) -> Option<String> {
        self.pressed.get(device).cloned()
    }

    pub fn is_empty(&self) -> bool {
        self.going.is_empty()
    }

    /// Nobody will hear how those go on that are older than `patience`.
    pub fn forget_older(&mut self, patience: std::time::Duration) {
        self.going.retain(|_, run| run.since.elapsed() < patience);
    }

    /// Nobody will hear how anything goes on.
    pub fn forget(&mut self) {
        self.going.clear();
        self.early.clear();
    }
}

impl Shared {
    pub fn new(pace: Pace, wishes: BTreeMap<String, Wish>) -> Arc<Self> {
        Arc::new(Self {
            pace,
            line: Mutex::default(),
            devices: Mutex::default(),
            runs: Mutex::default(),
            news: Notify::new(),
            wishes,
            turns: Mutex::default(),
            room: Semaphore::new(TOGETHER),
        })
    }

    pub fn connected_by(&self, line: Option<Arc<Line>>) {
        *self.line.lock() = line;
    }

    /// What the household says of `device`.
    pub fn wish(&self, device: &Device) -> Wish {
        let wish = self.wishes.get(&device.label);
        let wish = wish.or_else(|| self.wishes.get(&device.url));
        wish.cloned().unwrap_or_default()
    }

    fn device(&self, url: &str) -> Result<(Arc<Line>, Device), ControlError> {
        let away = || ControlError::Unreachable(AWAY.to_owned());
        let line = self.line.lock().clone().ok_or_else(away)?;
        let device = self.devices.lock().get(url).cloned();
        let gone = || ControlError::Unreachable("your Somfy box does not know it".to_owned());
        let device = device.ok_or_else(gone)?;
        if !device.is_there() {
            let why = "it does not answer your Somfy box";
            return Err(ControlError::Unreachable(why.to_owned()));
        }
        Ok((line, device))
    }

    /// Have the box do `command` with the device `url`. An order whose answer
    /// is lost is not given again: the motor may be running already.
    async fn give(&self, url: &str, command: Command) -> Result<(), ControlError> {
        let device = self.device(url)?.1;
        let mut order = things::order(&device, self.wish(&device).class, &command)?;
        let mut number = self.runs.lock().wanted(url, order.part);
        // One motor moves a blind and its slats, and would stop for the second
        // order: it gets both in one, or the slats wait until it has arrived.
        while let Part::Slats(slats) = order.part {
            let Some((whole, way)) = self.runs.lock().is_on_its_way(url) else {
                break;
            };
            let together = whole.zip(slats);
            let together =
                together.and_then(|(whole, slats)| things::both(&device, whole, slats, way));
            if let Some(both) = together {
                // It takes the place of the first one.
                order = both;
                number = self.runs.lock().wanted(url, order.part);
                break;
            }
            sleep(self.pace.ask_soon).await;
            if !self.runs.lock().is_last(url, order.part, number) {
                return Ok(());
            }
        }
        let mut pause = self.pace.busy_pause;
        let mut left = self.pace.busy_times;
        let answer = loop {
            match self.once(url, number, &order).await {
                Err(Refusal::Busy) if left > 0 => {
                    left -= 1;
                    sleep(pause).await;
                    pause *= 2;
                }
                // Somebody has wanted something else of it since. Before or
                // after it has gone out makes no difference to whoever asked.
                Err(Refusal::Late) => return Ok(()),
                Err(Refusal::Busy) => {
                    let why = "your Somfy box has too much to do at the moment, try it again later";
                    return Err(ControlError::Unsuitable(why.to_owned()));
                }
                Err(Refusal::Other(error)) => return Err(error),
                Ok(answer) => break answer,
            }
        };
        if command == Command::Press {
            self.runs.lock().pressed.insert(url.to_owned(), now());
        }
        self.news.notify_one();
        match timeout(self.pace.first_word, answer).await {
            // The box can have brought it there by itself.
            Ok(Ok(Err(_))) if self.has_arrived(url, &order) => Ok(()),
            Ok(Ok(Err(why))) => Err(ControlError::Unsuitable(format!("it did not move: {why}"))),
            // It moves, or has moved, or nobody has said anything yet.
            _ => Ok(()),
        }
    }

    /// Whether the device `url` is where `order` was to bring it.
    fn has_arrived(&self, url: &str, order: &Order) -> bool {
        let device = self.devices.lock().get(url).cloned();
        let goal = order.goal.zip(device);
        goal.is_some_and(|(goal, device)| things::is_at(&device, self.wish(&device).class, goal))
    }

    async fn once(
        &self,
        url: &str,
        number: u64,
        order: &Order,
    ) -> Result<oneshot::Receiver<Result<(), String>>, Refusal> {
        let turn = self.turns.lock().entry(url.to_owned()).or_default().clone();
        let _turn = turn.lock().await;
        let _room = if order.command == "stop" {
            None
        } else {
            self.room.acquire().await.ok()
        };
        let (line, device) = self.device(url).map_err(Refusal::Other)?;
        if !self.runs.lock().is_last(url, order.part, number) {
            return Err(Refusal::Late);
        }
        let id = line.apply(&device, order.command, &order.parameters).await;
        let id = id.map_err(|failed| match failed {
            Failed::Busy => Refusal::Busy,
            Failed::Refused(_) => Refusal::Other(ControlError::Unsuitable(format!(
                "your Somfy box did not take the order: {failed}"
            ))),
            failed => Refusal::Other(ControlError::Unreachable(format!(
                "your Somfy box: {failed}"
            ))),
        })?;
        let (tell, answer) = oneshot::channel();
        let run = Run {
            device: url.to_owned(),
            part: order.part,
            number,
            way: order.way,
            goal: order.goal,
            since: Instant::now(),
            tell: Some(tell),
        };
        let mut runs = self.runs.lock();
        // Nobody listens any more, so nobody will hear how it goes on.
        if self.line.lock().is_some() {
            runs.begin(&id, run);
        }
        drop(runs);
        Ok(answer)
    }
}

/// Why an order has not gone out.
enum Refusal {
    Busy,
    /// Somebody has wanted something else of the same device meanwhile.
    Late,
    Other(ControlError),
}

/// The way from the home to one device.
pub struct Motor {
    pub url: String,
    pub shared: Arc<Shared>,
}

impl Control for Motor {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(self.shared.give(&self.url, command))
    }
}
