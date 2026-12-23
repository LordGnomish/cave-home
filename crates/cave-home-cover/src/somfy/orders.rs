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
use super::things::{self, Order, Way};
use crate::shown::now;
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use tokio::sync::{Mutex as Turn, Notify, oneshot};
use tokio::time::{Instant, sleep, timeout};

/// How many orders are remembered whose id nobody knows yet: the news can be
/// faster than the answer to an order.
const EARLY: usize = 32;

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
    /// Orders go out one after the other, in the order in which they come.
    turn: Turn<()>,
}

/// What the box does because of the home.
#[derive(Default)]
pub struct Runs {
    /// By the id the box has given it.
    going: HashMap<String, Run>,
    /// How those go on that nobody knows yet.
    early: VecDeque<(String, Progress)>,
    /// The number of the last order for each device. An older one that has not
    /// gone out yet is not to go out any more.
    last: HashMap<String, u64>,
    count: u64,
    /// Why the last order for a device came to nothing.
    problems: HashMap<String, String>,
    /// When the button of a device was pressed last.
    pressed: HashMap<String, String>,
}

struct Run {
    device: String,
    number: u64,
    way: Option<Way>,
    since: Instant,
    /// For whoever has given the order.
    tell: Option<oneshot::Sender<Result<(), String>>>,
}

impl Runs {
    /// Somebody wants something of `device`. Returns the number of the order.
    fn wanted(&mut self, device: &str) -> u64 {
        self.count += 1;
        self.last.insert(device.to_owned(), self.count);
        self.count
    }

    fn is_last(&self, device: &str, number: u64) -> bool {
        self.last.get(device) == Some(&number)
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
        if self.is_last(&run.device, run.number) {
            match &result {
                Ok(()) => drop(self.problems.remove(&run.device)),
                Err(why) => drop(self.problems.insert(run.device.clone(), why.clone())),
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
            .find(|run| run.device == device && self.is_last(device, run.number))
            .and_then(|run| run.way)
    }

    pub fn problem(&self, device: &str) -> Option<String> {
        self.problems.get(device).cloned()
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
    pub fn new(pace: Pace) -> Arc<Self> {
        Arc::new(Self {
            pace,
            line: Mutex::default(),
            devices: Mutex::default(),
            runs: Mutex::default(),
            news: Notify::new(),
            turn: Turn::default(),
        })
    }

    pub fn connected_by(&self, line: Option<Arc<Line>>) {
        *self.line.lock() = line;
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
        let order = things::order(&self.device(url)?.1, &command)?;
        let number = self.runs.lock().wanted(url);
        let mut pause = self.pace.busy_pause;
        let mut left = self.pace.busy_times;
        let answer = loop {
            match self.once(url, number, &order).await {
                Err(Refusal::Busy) if left > 0 => {
                    left -= 1;
                    sleep(pause).await;
                    pause *= 2;
                }
                Err(refusal) => return Err(refusal.into()),
                Ok(answer) => break answer,
            }
        };
        if command == Command::Press {
            self.runs.lock().pressed.insert(url.to_owned(), now());
        }
        self.news.notify_one();
        match timeout(self.pace.first_word, answer).await {
            Ok(Ok(Err(why))) => Err(ControlError::Unsuitable(format!("it did not move: {why}"))),
            // It moves, or has moved, or nobody has said anything yet.
            _ => Ok(()),
        }
    }

    async fn once(
        &self,
        url: &str,
        number: u64,
        order: &Order,
    ) -> Result<oneshot::Receiver<Result<(), String>>, Refusal> {
        let _turn = self.turn.lock().await;
        let (line, device) = self.device(url).map_err(Refusal::Other)?;
        if !self.runs.lock().is_last(url, number) {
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
            number,
            way: order.way,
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

impl From<Refusal> for ControlError {
    fn from(refusal: Refusal) -> Self {
        let why = match refusal {
            Refusal::Other(error) => return error,
            Refusal::Busy => "your Somfy box has too much to do at the moment, try it again later",
            Refusal::Late => "somebody has wanted something else of it in the meantime",
        };
        Self::Unsuitable(why.to_owned())
    }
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
