// SPDX-License-Identifier: Apache-2.0
//! The device from the start of the home to its stop, and the way to its door.

use super::line::{Failed, Line, Order};
use super::things::{Door, PLATFORM, Said, Way, things};
use super::{GarageConfig, GarageError, GarageStatus};
use crate::LOG;
use crate::shown::Shown;
use crate::somfy::is_a_host;
use cave_home_hub::command::Cover;
use cave_home_hub::{BoxFuture, Command, Control, ControlError, Home, Refused};
use cave_home_tries::Backoff;
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::sync::{Mutex as Turn, Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

/// How often in a row the device may not answer before it is away.
const MISSES: u32 = 2;

/// The door of an `OpenGarage` in the home, for as long as this is not stopped.
/// One that is only dropped ends as well.
#[derive(Debug)]
pub struct Garage {
    status: Arc<Mutex<GarageStatus>>,
    /// Dropped to end the task.
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

/// What the task and the way to the door share.
struct Shared {
    line: Line,
    config: GarageConfig,
    known: Mutex<Known>,
    /// Told when somebody has moved the door.
    news: Notify,
    /// One order after the other.
    turn: Turn<()>,
}

#[derive(Default)]
struct Known {
    /// What it was told by the first time. Another one is another door.
    mac: Option<String>,
    /// Where the door is on its way to, and until when it has time.
    goes: Option<(Order, Instant)>,
    /// Why it has not arrived, and where it was to go.
    problem: Option<(Order, String)>,
}

impl Garage {
    /// Bring the door of `config` into `home`.
    ///
    /// It does not wait for the device. How things are says
    /// [`status`](Self::status). To be called in a tokio runtime.
    ///
    /// # Errors
    /// The address is none.
    pub fn start(config: &GarageConfig, home: &Home) -> Result<Self, GarageError> {
        if !is_a_host(&config.host) {
            return Err(GarageError::Address(config.host.clone()));
        }
        let shared = Arc::new(Shared {
            line: Line::new(config).map_err(GarageError::NoWay)?,
            config: config.clone(),
            known: Mutex::default(),
            news: Notify::new(),
            turn: Turn::default(),
        });
        let status = Arc::new(Mutex::new(GarageStatus::Connecting));
        let mut keeper = Keeper {
            shown: Shown::new(home.clone(), PLATFORM),
            shared,
            status: status.clone(),
        };
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            tokio::select! {
                () = keeper.run() => {}
                _ = stopped => {}
            }
            keeper.end();
        });
        Ok(Self {
            status,
            stop: Some(stop),
            task: Some(task),
        })
    }

    /// How things are with the device at the moment.
    #[must_use]
    pub fn status(&self) -> GarageStatus {
        *self.status.lock()
    }

    /// End it, and wait until it has ended. The door is not available then.
    pub async fn stop(mut self) {
        drop(self.stop.take());
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Garage {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

struct Keeper {
    shown: Shown,
    shared: Arc<Shared>,
    status: Arc<Mutex<GarageStatus>>,
}

impl Keeper {
    /// Ask again and again, until the home stops.
    async fn run(&mut self) {
        let pace = self.shared.config.pace;
        let mut pauses = Backoff::new(pace.ask, pace.longest_pause);
        let mut misses = 0;
        loop {
            let asked_at = Instant::now();
            let pause = match self.look().await {
                Ok(said) => {
                    misses = 0;
                    pauses.reset();
                    if self.take(&said).is_err() {
                        return;
                    }
                    if self.shared.known.lock().goes.is_some() {
                        pace.ask_soon
                    } else {
                        pace.ask
                    }
                }
                Err(status) => {
                    misses += 1;
                    let is_away = status != GarageStatus::Away || misses >= MISSES;
                    if is_away && self.lost(status).is_err() {
                        return;
                    }
                    pauses.next_delay()
                }
            };
            tokio::select! {
                () = sleep_until(asked_at + pause) => {}
                () = self.shared.news.notified() => {}
            }
        }
    }

    async fn look(&self) -> Result<Said, GarageStatus> {
        let said = self.shared.line.state().await;
        let said = said.map_err(|failed| {
            tracing::debug!(target: LOG, "the OpenGarage has no answer: {failed:?}");
            match failed {
                Failed::Silence(_) => GarageStatus::Away,
                Failed::Strange | Failed::Refused(_) => GarageStatus::OtherDevice,
            }
        })?;
        let said = Said::read(&said).ok_or(GarageStatus::OtherDevice)?;
        if self.shared.is_ours(&said) {
            Ok(said)
        } else {
            Err(GarageStatus::OtherDevice)
        }
    }

    fn take(&mut self, said: &Said) -> Result<(), Refused> {
        let (goes, problem) = {
            let mut known = self.shared.known.lock();
            if let Some(why) = known.follow(said) {
                tracing::warn!(
                    target: LOG,
                    "your garage door: {why} — look at it before you try again"
                );
            }
            let problem = known.problem.clone();
            (known.goes.map(|(order, _)| order), problem)
        };
        let control: Arc<dyn Control> = Arc::new(TheDoor(self.shared.clone()));
        let name = self.shared.config.name.as_deref();
        let all = things(
            said,
            name,
            goes,
            problem.as_ref().map(|(_, why)| &**why),
            &control,
        );
        self.shown.show(all)?;
        let before = std::mem::replace(&mut *self.status.lock(), GarageStatus::Connected);
        match before {
            GarageStatus::Connected => {}
            GarageStatus::Connecting => tracing::info!(target: LOG, "connected to your OpenGarage"),
            // Whoever has read what was the matter is to read this as well.
            _ => tracing::warn!(target: LOG, "the OpenGarage at your garage door is there again"),
        }
        Ok(())
    }

    fn lost(&mut self, status: GarageStatus) -> Result<(), Refused> {
        let before = std::mem::replace(&mut *self.status.lock(), status);
        if before != status {
            tracing::warn!(target: LOG, "{}", status.message().unwrap_or_default());
        }
        self.shown.hide()
    }

    fn end(&mut self) {
        // A home that has stopped says so, and shows nothing any more.
        let _ = self.shown.hide();
        *self.status.lock() = GarageStatus::Stopped;
    }
}

impl Known {
    /// See what has become of the last order. Returns what a person should
    /// know, once.
    fn follow(&mut self, said: &Said) -> Option<String> {
        let has_arrived = |order: Order| match order {
            Order::Open => said.door == Door::Open,
            Order::Close => said.door == Door::Closed,
        };
        // It may only have been slow, or somebody has helped.
        self.problem = self
            .problem
            .take()
            .filter(|(order, _)| !has_arrived(*order));
        let (order, until) = self.goes?;
        if has_arrived(order) {
            self.goes = None;
            return None;
        }
        // Whoever drives through below a door that opens does not stop it.
        let is_blocked = order == Order::Close && said.way == Way::Blocked;
        if !is_blocked && Instant::now() < until {
            return None;
        }
        self.goes = None;
        let mut why = match order {
            Order::Open => "it was to open, and has not",
            Order::Close => "it was to close, and has not",
        }
        .to_owned();
        if is_blocked {
            why.push_str(": something is in its way");
        }
        self.problem = Some((order, why.clone()));
        Some(why)
    }
}

/// The way from the home to the door.
struct TheDoor(Arc<Shared>);

impl Control for TheDoor {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let order = match command {
                Command::Cover(Cover::Open) => Order::Open,
                Command::Cover(Cover::Close) => Order::Close,
                // It has not said that it can do anything else.
                _ => return Err(ControlError::NotSupported),
            };
            self.0.give(order).await
        })
    }
}

impl Shared {
    /// Whether `said` comes from the device that was here first.
    fn is_ours(&self, said: &Said) -> bool {
        let mut known = self.known.lock();
        *known.mac.get_or_insert_with(|| said.mac.clone()) == said.mac
    }

    async fn give(&self, order: Order) -> Result<(), ControlError> {
        let _turn = self.turn.lock().await;
        let away = |why: &str| ControlError::Unreachable(why.to_owned());
        let no = |why: &str| ControlError::Unsuitable(why.to_owned());
        // How it was a few seconds ago is not enough to move a door by.
        let said = self.line.state().await;
        let said = said.ok().and_then(|said| Said::read(&said));
        let said = said.filter(|said| self.is_ours(said));
        let said = said.ok_or_else(|| away("your OpenGarage does not answer"))?;
        // When the device does not know where the door is, no order goes out,
        // neither to open nor to close.
        if said.door == Door::Unknown {
            let word = match order {
                Order::Open => "open",
                Order::Close => "close",
            };
            return Err(no(&format!(
                "your OpenGarage does not know where the door is, so it is not told to {word} — \
                 look at the door before you try again"
            )));
        }
        let goes = self.known.lock().goes.map(|(order, _)| order);
        let is_done = match order {
            Order::Open => matches!(said.door, Door::Open | Door::Opening),
            Order::Close => matches!(said.door, Door::Closed | Door::Closing),
        };
        // Somebody else can move it as well, at the wall or with a remote
        // control.
        let moves = match said.door {
            Door::Opening => Some(Order::Open),
            Door::Closing => Some(Order::Close),
            _ => None,
        };
        // A door that goes the other way still is where it was.
        let is_turned = goes.or(moves).is_some_and(|way| way != order);
        if goes == Some(order) || (is_done && !is_turned) {
            return Ok(());
        }
        if is_turned && !said.knows_ways {
            return Err(no(
                "the door moves at the moment, and can only be stopped at the door itself: try it \
                 again when it stands still",
            ));
        }
        // An order to close goes out only when the device says that the way is
        // clear. A device that says nothing of the way — no sensor, or one
        // that has failed — is not known, and after a new start nobody can
        // know it either.
        if order == Order::Close {
            match said.way {
                Way::Blocked => return Err(no("something is in the way of the door")),
                Way::Clear => {}
                Way::Unknown => {
                    return Err(no(
                        "your OpenGarage cannot tell whether the way is clear, so somebody has \
                         to close it at the door itself",
                    ));
                }
            }
        }
        // From here on the door may move, whether anybody hears of it or not:
        // the answer can be lost, and whoever has asked may not wait for it.
        let before = {
            let mut known = self.known.lock();
            let until = Instant::now() + self.config.pace.travel;
            let goes = known.goes.replace((order, until));
            (goes, known.problem.take())
        };
        let _wake = Wake(&self.news);
        let given = self.line.give(order, said.takes_bodies).await;
        if let Err(Failed::Refused(_)) = given {
            let mut known = self.known.lock();
            (known.goes, known.problem) = before;
        }
        given.map_err(|failed| match failed {
            Failed::Silence(_) => away(
                "your OpenGarage has not said whether it has heard: look at the door before you \
                 try it again",
            ),
            Failed::Strange => {
                away("your OpenGarage has answered something that nobody understands")
            }
            Failed::Refused(2) => no(
                "your OpenGarage does not take the key: write the one from its settings into \
                 yours",
            ),
            Failed::Refused(16) => {
                no("your OpenGarage does not know this order: update its software")
            }
            Failed::Refused(48) => no("your OpenGarage cannot move the door as it is now"),
            Failed::Refused(number) => {
                no(&format!("your OpenGarage says no, with number {number}"))
            }
        })
    }
}

/// Has somebody look at the door when an order has gone out, whatever becomes of
/// whoever has given it.
struct Wake<'a>(&'a Notify);

impl Drop for Wake<'_> {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}
