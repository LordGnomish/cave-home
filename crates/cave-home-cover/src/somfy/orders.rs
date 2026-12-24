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
use super::kinds::ONE_BUTTON;
use super::line::{Failed, Line};
use super::names::Names;
use super::said::{Device, Progress};
use super::things::{self, Button, Order, Part, Way, Wish};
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
    /// What the household says of its devices.
    pub names: Mutex<Names>,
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
    /// The same for what somebody else has it do, with the app say. One order can
    /// be for several devices.
    others: HashMap<String, Vec<Other>>,
    /// How those go on that nobody knows yet.
    early: VecDeque<(String, Progress)>,
    /// The number of the last order for each device, and for its slats. An older
    /// one that has not gone out yet is not to go out any more.
    last: HashMap<(String, bool), u64>,
    count: u64,
    /// Why the last order for a device came to nothing, and where it was to go.
    problems: HashMap<String, (String, Option<u8>)>,
    /// When the buttons of a device were pressed last, by their keys.
    pressed: HashMap<String, BTreeMap<String, String>>,
    /// The last press for each door or gate with a single button.
    moved: HashMap<String, Press>,
}

/// What somebody else has the box do with one device.
struct Other {
    device: String,
    way: Option<Way>,
    since: Instant,
}

/// Somebody wants a door or a gate with a single button to move.
#[derive(Clone, Copy)]
struct Press {
    since: Instant,
    /// Whether the box has it. Before that, the door stands still.
    is_out: bool,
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
        self.others.remove(id);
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
            if progress != Progress::Running {
                self.others.remove(id);
            }
            // It may be one of the home, whose id is still on its way here.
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

    /// Somebody else has the box do `command` with `device` under this id.
    pub fn by_others(&mut self, id: &str, device: &str, command: &str, way: Option<Way>) {
        if self.going.contains_key(id) {
            return;
        }
        if command == ONE_BUTTON {
            // Whoever has pressed it, the next press would stop it.
            let press = Press {
                since: Instant::now(),
                is_out: true,
            };
            self.moved.insert(device.to_owned(), press);
        }
        self.others.entry(id.to_owned()).or_default().push(Other {
            device: device.to_owned(),
            way,
            since: Instant::now(),
        });
    }

    /// Which way `device` goes because of the last order, or because somebody
    /// else wants it.
    pub fn way(&self, device: &str) -> Option<Way> {
        let mut own = self.going.values();
        let own = own
            .find(|run| run.device == device && self.is_last(device, run.part, run.number))
            .map(|run| run.way);
        let others = || {
            let others = self.others.values().flatten();
            let others = others.filter(|other| other.device == device);
            others.max_by_key(|other| other.since).map(|run| run.way)
        };
        own.or_else(others).flatten()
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

    fn has_pressed(&mut self, device: &str, key: &str) {
        let pressed = self.pressed.entry(device.to_owned()).or_default();
        pressed.insert(key.to_owned(), now());
    }

    pub fn pressed(&self, device: &str) -> BTreeMap<String, String> {
        self.pressed.get(device).cloned().unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.going.is_empty() && self.others.is_empty()
    }

    /// Nobody will hear how those go on that are older than `patience`.
    pub fn forget_older(&mut self, patience: std::time::Duration) {
        self.going.retain(|_, run| run.since.elapsed() < patience);
        self.others.retain(|_, others| {
            others.retain(|other| other.since.elapsed() < patience);
            !others.is_empty()
        });
    }

    /// Nobody will hear how anything goes on.
    pub fn forget(&mut self) {
        self.going.clear();
        self.others.clear();
        self.early.clear();
    }
}

impl Shared {
    pub fn new(pace: Pace, names: Names) -> Arc<Self> {
        Arc::new(Self {
            pace,
            line: Mutex::default(),
            devices: Mutex::default(),
            runs: Mutex::default(),
            news: Notify::new(),
            names: Mutex::new(names),
            turns: Mutex::default(),
            room: Semaphore::new(TOGETHER),
        })
    }

    pub fn connected_by(&self, line: Option<Arc<Line>>) {
        *self.line.lock() = line;
    }

    /// What the household says of `device`.
    pub fn wish(&self, device: &Device) -> Wish {
        self.names.lock().wish(device)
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

    /// Have the box do what `make` makes of the device `url`. An order whose
    /// answer is lost is not given again: the motor may be running already.
    async fn give(
        self: &Arc<Self>,
        url: &str,
        make: impl Fn(&Device, &Wish) -> Result<Order, ControlError> + Send + Sync,
    ) -> Result<(), ControlError> {
        let device = self.device(url)?.1;
        let mut order = make(&device, &self.wish(&device))?;
        if order.command == ONE_BUTTON && !order.is_stop {
            self.may_press(url)?;
        }
        let mut number = self.runs.lock().wanted(url, order.part);
        // One motor moves a blind and its slats, and would stop for the second
        // order: it gets both in one, or the slats wait until it has arrived.
        let on_its_way = self.runs.lock().is_on_its_way(url);
        if let (Part::Slats(slats), Some((whole, way))) = (order.part, on_its_way) {
            let together = whole.zip(slats);
            let together =
                together.and_then(|(whole, slats)| things::both(&device, whole, slats, way));
            if let Some(both) = together {
                // It takes the place of the first one.
                order = both;
                number = self.runs.lock().wanted(url, order.part);
            } else {
                // Whoever wants that has something else to do meanwhile.
                let (shared, url) = (self.clone(), url.to_owned());
                let turning = tokio::spawn(async move {
                    shared.arrived(&url, number, order.part).await;
                    shared.have_done(&url, number, &order).await
                });
                let turned = timeout(self.pace.first_word, turning).await;
                return turned.map_or(Ok(()), |turned| turned.unwrap_or(Ok(())));
            }
        }
        self.have_done(url, number, &order).await
    }

    /// Wait until the blind `url` has arrived, or somebody wants something else of
    /// this `part`.
    async fn arrived(&self, url: &str, number: u64, part: Part) {
        loop {
            {
                let runs = self.runs.lock();
                if runs.is_on_its_way(url).is_none() || !runs.is_last(url, part, number) {
                    return;
                }
            }
            sleep(self.pace.ask_soon).await;
        }
    }

    /// Have the box do `order`, and wait for the first word about it.
    async fn have_done(&self, url: &str, number: u64, order: &Order) -> Result<(), ControlError> {
        let answer = match self.go_out(url, number, order).await {
            Ok(answer) => answer,
            // Somebody has wanted something else of it since. Before or after it
            // has gone out makes no difference to whoever asked.
            Err(Refusal::Late) => return Ok(()),
            Err(Refusal::Busy) => {
                return Err(ControlError::Unsuitable(
                    "your Somfy box has too much to do at the moment, try it again later"
                        .to_owned(),
                ));
            }
            Err(Refusal::Other(error) | Refusal::Lost(error)) => return Err(error),
        };
        self.news.notify_one();
        match timeout(self.pace.first_word, answer).await {
            // The box can have brought it there by itself.
            Ok(Ok(Err(_))) if self.has_arrived(url, order) => Ok(()),
            Ok(Ok(Err(why))) => Err(ControlError::Unsuitable(format!("it did not move: {why}"))),
            // It moves, or has moved, or nobody has said anything yet.
            _ => Ok(()),
        }
    }

    /// Remember that a door or a gate with a single button moves from now on.
    ///
    /// # Errors
    /// It moves already, as far as anybody knows, and another press would stop
    /// it.
    fn may_press(&self, url: &str) -> Result<(), ControlError> {
        let mut runs = self.runs.lock();
        let press = runs.moved.get(url);
        let may_move = press.is_some_and(|press| press.since.elapsed() < self.pace.one_button);
        if !may_move {
            let press = Press {
                since: Instant::now(),
                is_out: false,
            };
            runs.moved.insert(url.to_owned(), press);
        }
        drop(runs);
        if may_move {
            let why = "it may still move, and its only button would stop it: wait a little";
            return Err(ControlError::Unsuitable(why.to_owned()));
        }
        Ok(())
    }

    /// Whether a door or a gate with a single button moves, as far as anybody
    /// knows, so that a press stops it.
    fn moves(&self, url: &str) -> bool {
        let press = self.runs.lock().moved.get(url).copied();
        press.is_some_and(|press| press.is_out && press.since.elapsed() < self.pace.one_button)
    }

    /// Remember what has become of a press.
    fn note(&self, url: &str, order: &Order, result: Result<(), &Refusal>) {
        let moved = &mut self.runs.lock().moved;
        match (order.is_stop, result) {
            // Nobody knows whether it has stopped, or it goes on.
            (true, Err(_)) => {}
            // It may move from now on.
            (false, Ok(()) | Err(Refusal::Lost(_))) => {
                let press = Press {
                    since: Instant::now(),
                    is_out: true,
                };
                moved.insert(url.to_owned(), press);
            }
            // It stands still, so the next press is the first.
            (true, Ok(())) | (false, Err(_)) => drop(moved.remove(url)),
        }
    }

    /// Give `order`, and give it again as long as the box has no time for it.
    async fn go_out(
        &self,
        url: &str,
        number: u64,
        order: &Order,
    ) -> Result<oneshot::Receiver<Result<(), String>>, Refusal> {
        let mut pause = self.pace.busy_pause;
        let mut left = self.pace.busy_times;
        loop {
            match self.once(url, number, order).await {
                Err(Refusal::Busy) if left > 0 => {
                    left -= 1;
                    sleep(pause).await;
                    pause *= 2;
                }
                Err(refusal) => {
                    if order.command == ONE_BUTTON {
                        self.note(url, order, Err(&refusal));
                    }
                    return Err(refusal);
                }
                answer => return answer,
            }
        }
    }

    /// Bring the device `url` and its slats to these positions at once, both from
    /// 0 for closed to 100.
    pub async fn position_and_slats(
        self: &Arc<Self>,
        url: &str,
        whole: u8,
        slats: u8,
    ) -> Result<(), ControlError> {
        self.give(url, |device, wish| {
            things::position_and_slats(device, wish, whole, slats)
        })
        .await
    }

    /// Whether the device `url` is where `order` was to bring it.
    fn has_arrived(&self, url: &str, order: &Order) -> bool {
        let device = self.devices.lock().get(url).cloned();
        let goal = order.goal.zip(device);
        goal.is_some_and(|(goal, device)| things::is_at(&device, &self.wish(&device), goal))
    }

    async fn once(
        &self,
        url: &str,
        number: u64,
        order: &Order,
    ) -> Result<oneshot::Receiver<Result<(), String>>, Refusal> {
        let turn = self.turns.lock().entry(url.to_owned()).or_default().clone();
        let _turn = turn.lock().await;
        let _room = if order.is_stop {
            None
        } else {
            self.room.acquire().await.ok()
        };
        let (line, device) = self.device(url).map_err(Refusal::Other)?;
        if !self.runs.lock().is_last(url, order.part, number) {
            return Err(Refusal::Late);
        }
        if order.command == ONE_BUTTON && order.is_stop && !self.moves(url) {
            // A press would move it.
            return Err(Refusal::Late);
        }
        let id = line.apply(&device, order.command, &order.parameters).await;
        let id = id.map_err(|failed| match failed {
            Failed::Busy => Refusal::Busy,
            Failed::Refused(_) => Refusal::Other(ControlError::Unsuitable(format!(
                "your Somfy box did not take the order: {failed}"
            ))),
            failed => Refusal::Lost(ControlError::Unreachable(format!(
                "your Somfy box: {failed}"
            ))),
        })?;
        if order.command == ONE_BUTTON {
            self.note(url, order, Ok(()));
        }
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
    /// It has gone out, and nobody knows whether it has arrived.
    Lost(ControlError),
    Other(ControlError),
}

/// The way from the home to one device, or to one of its buttons.
pub struct Motor {
    pub url: String,
    pub button: Option<Button>,
    pub shared: Arc<Shared>,
}

impl Control for Motor {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let Some(button) = &self.button else {
                let make = |device: &Device, wish: &Wish| things::order(device, wish, &command);
                return self.shared.give(&self.url, make).await;
            };
            if command != Command::Press {
                return Err(ControlError::NotSupported);
            }
            let make = |device: &Device, _: &Wish| things::press(device, button);
            self.shared.give(&self.url, make).await?;
            self.shared.runs.lock().has_pressed(&self.url, &button.key);
            self.shared.news.notify_one();
            Ok(())
        })
    }
}
