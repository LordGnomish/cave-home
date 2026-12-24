// SPDX-License-Identifier: Apache-2.0
//! A running evcc in the home (ADR-035).
//!
//! evcc (<https://evcc.io>, MIT) charges cars from the sun. A household that
//! has it has its meters, its battery and its wallboxes there, and this puts
//! them into the home.
//!
//! ```no_run
//! use cave_home_energy::Address;
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_solar_evcc::home::{Evcc, EvccConfig, PORT};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let config = EvccConfig::at(Address::read("192.0.2.10", PORT)?);
//! let evcc = Evcc::start(config, &home)?;
//! // … the charge points are in `home.states()` a moment later. For one that
//! // the household calls Garage:
//! let data = serde_json::json!({ "entity_id": "select.garage_mode", "option": "now" });
//! home.services().call("select", "select_option", Some(data), None, false).await?;
//! evcc.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What the home gets
//!
//! | device | unique id | what it is |
//! |---|---|---|
//! | the house | `evcc_grid_power` | above 0 it comes from the grid |
//! | | `evcc_grid_energy`, `evcc_grid_return_energy` | the counters of the meter at the grid |
//! | | `evcc_pv_power`, `evcc_pv_energy` | what the roof gives |
//! | | `evcc_battery_power`, `evcc_battery_soc` | above 0 the battery gives |
//! | | `evcc_battery_energy`, `evcc_battery_return_energy` | what it has given and taken |
//! | | `evcc_home_power` | what the house takes without cars and battery |
//! | each charge point | `evcc_loadpoint_1_status` | `disconnected`, `connected` or `charging`, with the `vehicle` |
//! | | `…_charge_power`, `…_session_energy`, `…_total_energy`, `…_vehicle_soc` | |
//! | | `…_mode` | a `select` |
//! | | `…_alwayscharge` | a `select`: `on`, or `once` until the car leaves, charges it a little also without sun |
//! | | `…_limitsoc`, `…_mincurrent`, `…_maxcurrent` | each a `number` |
//!
//! `evcc` in front is [`EvccConfig::id`]; charge points are counted as evcc
//! counts them. What evcc has never said is not in the home.
//!
//! The modes are those of the evcc that runs: `off`, `pv`, `minpv` and `now`,
//! or `off`, `smart` and `now` for newer versions. A limit of 0 is none; evcc
//! forgets it when the car leaves.
//!
//! `select.select_option` and `number.set_value` set them. evcc says afterwards
//! what has become of it, and that is what the home shows.
//!
//! # The connection
//!
//! evcc tells of every change over its WebSocket. Where that is not possible
//! it is asked for its state again and again. When it does not answer twice,
//! its things are not available, and the log says so once.

mod state;
mod things;

use cave_home_energy::http::{self, Question, ask};
use cave_home_energy::{Address, Board, Kind, Lang, Pace, Pauses, number};
use cave_home_hub::{BoxFuture, Command, Control, ControlError, Home, Refused};
use futures::{SinkExt, StreamExt};
use state::State;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use things::{Knob, PLATFORM, shelves};
use thiserror::Error;
use tokio::net::TcpStream;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, sleep_until, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Bytes, Message};

/// So much is read from a connection at once, and kept for it as long as it lasts.
const READ_AT_ONCE: usize = 4 * 1024;

const LOG: &str = "cave_home_solar_evcc";

/// The door at which evcc listens.
pub const PORT: u16 = 7070;

/// The most evcc says at once. Its forecasts are the largest part of it.
const REPORT: usize = 4 * 1024 * 1024;

/// So often evcc may not answer before it counts as gone.
const MISSES: u32 = 2;

/// How long a change waits for the others that belong to it: evcc sends each
/// number by itself.
const TOGETHER: Duration = Duration::from_millis(100);

/// The settings of the adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvccConfig {
    pub address: Address,
    /// What the unique ids begin with. It is for ever, and only a household
    /// with two evcc needs another one than `evcc`.
    pub id: String,
    pub language: Lang,
    pub pace: Pace,
}

impl EvccConfig {
    /// The usual settings for the evcc at `address`.
    #[must_use]
    pub fn at(address: Address) -> Self {
        Self {
            address,
            id: PLATFORM.to_owned(),
            language: Lang::En,
            pace: Pace::default(),
        }
    }
}

/// Why the adapter has not started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("there is nothing evcc could be listened to on")]
pub struct NoRuntime;

/// The evcc of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
#[derive(Debug)]
pub struct Evcc {
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
}

impl Evcc {
    /// Listen to the evcc in `config` and keep `home` up to date until it is
    /// stopped. It does not wait for evcc.
    ///
    /// It runs on the tokio runtime this is called on.
    ///
    /// # Errors
    /// There is no such runtime.
    pub fn start(config: EvccConfig, home: &Home) -> Result<Self, NoRuntime> {
        let runtime = Handle::try_current().map_err(|_| NoRuntime)?;
        let (stop, stopped) = oneshot::channel();
        let listener = Listener {
            board: Board::new(home.clone(), PLATFORM),
            state: State::default(),
            shown: BTreeSet::new(),
            misses: 0,
            is_said: false,
            config,
        };
        Ok(Self {
            stop,
            running: runtime.spawn(listener.run(stopped)),
        })
    }

    /// Stop listening, and wait until nothing of it runs any more. What it has
    /// shown stays in the home and is not available.
    pub async fn stop(self) {
        let Self { stop, running } = self;
        // Nobody hears it if it has ended already.
        let _ = stop.send(());
        if let Err(error) = running.await {
            tracing::error!(target: LOG, "evcc has ended: {error} — start your home again");
        }
    }
}

struct Listener {
    config: EvccConfig,
    board: Board,
    state: State,
    /// What the unique ids of the devices that are shown begin with.
    shown: BTreeSet<String>,
    /// How often in a row evcc has not answered.
    misses: u32,
    is_said: bool,
}

type Line = WebSocketStream<TcpStream>;

impl Listener {
    async fn run(mut self, mut stopped: oneshot::Receiver<()>) {
        tokio::select! {
            biased;
            _ = &mut stopped => {}
            // It ends when the home has stopped.
            ended = self.listen() => {
                let _: Result<(), Refused> = ended;
            }
        }
        let _ = self.board.take_away("");
    }

    async fn listen(&mut self) -> Result<(), Refused> {
        let mut pauses = Pauses::new(self.config.pace);
        loop {
            let line = self.open().await;
            let has_spoken = match line {
                Some(line) => self.follow(line).await?,
                None => false,
            };
            if has_spoken {
                pauses.reset();
                sleep(pauses.grow()).await;
                continue;
            }
            // There is no line, or nothing comes that way.
            if self.look().await? {
                pauses.reset();
                sleep(self.config.pace.poll).await;
                continue;
            }
            self.miss()?;
            sleep(pauses.grow()).await;
        }
    }

    /// Connect to the WebSocket.
    async fn open(&self) -> Option<Line> {
        let address = &self.config.address;
        let config = WebSocketConfig::default()
            .read_buffer_size(READ_AT_ONCE)
            .max_message_size(Some(REPORT))
            .max_frame_size(Some(REPORT));
        let opening = async {
            let stream = http::connect(address).await.ok()?;
            let url = format!("ws://{address}/ws");
            tokio_tungstenite::client_async_with_config(url, stream, Some(config))
                .await
                .ok()
        };
        let (line, _) = timeout(self.config.pace.answer, opening).await.ok()??;
        Some(line)
    }

    /// Keep the home up to date with what evcc says on `line`, until that
    /// ends. Returns whether it has said anything.
    async fn follow(&mut self, mut line: Line) -> Result<bool, Refused> {
        let Pace { answer, poll, .. } = self.config.pace;
        // It begins with everything it knows.
        self.state = State::default();
        let mut has_spoken = false;
        // Until when it has to say something, and whether it has been asked.
        let (mut quiet, mut is_asked) = (Instant::now() + answer, true);
        let mut due: Option<Instant> = None;
        loop {
            let show = async {
                match due {
                    Some(moment) => sleep_until(moment).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                () = show => {
                    due = None;
                    self.show()?;
                }
                message = line.next() => {
                    let Some(Ok(message)) = message else {
                        return Ok(has_spoken);
                    };
                    (quiet, is_asked) = (Instant::now() + poll, false);
                    if let Message::Text(text) = message {
                        if self.state.hear(&text) {
                            has_spoken = true;
                            due = due.or_else(|| Some(Instant::now() + TOGETHER));
                        }
                    }
                }
                () = sleep_until(quiet) => {
                    // Nothing to say, or gone without a word.
                    let ping = line.send(Message::Ping(Bytes::new()));
                    if is_asked || !matches!(timeout(answer, ping).await, Ok(Ok(()))) {
                        return Ok(has_spoken);
                    }
                    (quiet, is_asked) = (Instant::now() + answer, true);
                }
            }
        }
    }

    /// Ask for the state once. Returns whether there was one.
    async fn look(&mut self) -> Result<bool, Refused> {
        let question = Question {
            path: "/api/state".to_owned(),
            limit: REPORT,
            ..Question::default()
        };
        let answer = ask(&self.config.address, question, self.config.pace.answer).await;
        let Some(state) = answer.ok().and_then(|answer| State::read(&answer)) else {
            return Ok(false);
        };
        self.state = state;
        self.show()?;
        Ok(true)
    }

    fn show(&mut self) -> Result<(), Refused> {
        let config = &self.config;
        let shelves = shelves(&self.state, &config.id, config.language);
        let now: BTreeSet<String> = shelves.iter().map(|shelf| shelf.prefix.clone()).collect();
        for gone in self.shown.difference(&now) {
            self.board.take_away(gone)?;
        }
        for shelf in shelves {
            for shown in shelf.shown {
                // A counter that is not read has not begun again.
                let is_kept = shown.thing.kind != Kind::Energy && self.board.has(&shown.thing);
                if shown.state.is_none() && !is_kept {
                    continue;
                }
                let state = shown.state.as_deref();
                let knob = shown.knob.zip(shelf.loadpoint);
                let way = knob.map(|(knob, place)| -> Arc<dyn Control> {
                    Arc::new(Way {
                        address: config.address.clone(),
                        within: config.pace.answer,
                        place,
                        knob,
                    })
                });
                self.board
                    .show_with(&shelf.info, &shown.thing, state, shown.more, way)?;
            }
        }
        self.shown = now;
        self.misses = 0;
        if std::mem::take(&mut self.is_said) {
            tracing::warn!(target: LOG, "evcc at {} answers now", self.config.address);
        }
        Ok(())
    }

    /// evcc has not answered.
    fn miss(&mut self) -> Result<(), Refused> {
        self.misses = self.misses.saturating_add(1);
        if self.misses < MISSES {
            return Ok(());
        }
        self.board.take_away("")?;
        if !self.is_said {
            self.is_said = true;
            tracing::warn!(
                target: LOG,
                "evcc at {} does not answer — check that it is running",
                self.config.address
            );
        }
        Ok(())
    }
}

/// The way to something that can be set at a charge point.
struct Way {
    address: Address,
    within: Duration,
    /// Its place, from 0.
    place: usize,
    knob: Knob,
}

impl Control for Way {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let value = match command {
                Command::Select(option) => Some(option),
                Command::Number(value) if self.knob == Knob::LimitSoc && value.fract() != 0.0 => {
                    let why = "the limit is a number without a fraction";
                    return Err(ControlError::Unsuitable(why.to_owned()));
                }
                Command::Number(value) => number(value),
                _ => None,
            };
            let value = value.ok_or(ControlError::NotSupported)?;
            // In the interface the charge points are counted from 1.
            let place = self.place + 1;
            let order = Question {
                path: format!("/api/loadpoints/{place}/{}/{value}", self.knob.path()),
                is_order: true,
                limit: REPORT,
                ..Question::default()
            };
            ask(&self.address, order, self.within).await?;
            Ok(())
        })
    }
}
