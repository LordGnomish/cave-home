// SPDX-License-Identifier: Apache-2.0
//! The inverters of an `OpenDTU` in the running home (ADR-035).
//!
//! Microinverters of Hoymiles speak over a radio of their own. A household can
//! run a small computer that listens to them, with `OpenDTU` on it
//! (<https://www.opendtu.solar>), and this asks that one. `OpenDTU` is GPL: its
//! source was not opened, and everything here is from its documentation
//! (ADR-002).
//!
//! ```no_run
//! use cave_home_energy::Address;
//! use cave_home_hub::{Home, HomeConfig};
//! use cave_home_solar_forecast::Site;
//! use cave_home_solar_hoymiles::home::{OpenDtu, OpenDtuConfig};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let config = OpenDtuConfig {
//!     site: Some(Site::new(52.5, 13.4)?),
//!     ..OpenDtuConfig::at(Address::read("192.0.2.10", 80)?)
//! };
//! let inverters = OpenDtu::start(config, &home)?;
//! // … they are in `home.states()` a moment later.
//! inverters.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What the home gets
//!
//! A device for each inverter, called as in `OpenDTU`. The unique ids are its
//! serial number with one of these behind it:
//!
//! | id | |
//! |---|---|
//! | `power`, `voltage`, `current`, `frequency`, `dc_power`, `temperature`, `efficiency` | |
//! | `energy_today`, `energy` | what it has made on the day and in total |
//! | `panel_1_power`, `panel_1_voltage`, `panel_1_current`, `panel_1_energy_today`, `panel_1_energy`, … | each panel, with the name it has in `OpenDTU` |
//! | `reachable` | a `binary_sensor`: whether it answers to `OpenDTU` |
//! | `limit` | a `number` in percent, if the password of `OpenDTU` is known |
//!
//! `number.set_value` sets the limit. It is the one that the inverter forgets
//! in the night: the documentation names the number for no other one, and
//! nothing is written to the memory of the inverter each time a rule changes
//! it.
//!
//! # Night
//!
//! Without sun an inverter has no power and does not answer. While the sun is
//! down, or after it has made nothing any more
//! ([`cave_home_solar_forecast::night`]), it gives 0 W and keeps what it has
//! made. At any other time it is not available, and the log says so once.

mod message;
mod things;

use cave_home_energy::http::{Login, NoAnswer, Question, ask};
use cave_home_energy::{Address, Board, Lang, Pace, Pauses};
use cave_home_hub::{BoxFuture, Command, Control, ControlError, DeviceInfo, Home, Refused};
use cave_home_solar_forecast::Site;
use cave_home_solar_forecast::night::may_sleep;
use message::{Inverter, inverters, is_taken, limit};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use things::{LIMIT_ID, REACHABLE_ID, Shown, reachable, things};
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::sleep;

const LOG: &str = "cave_home_solar_hoymiles";
const PLATFORM: &str = "opendtu";

/// The name for the settings of `OpenDTU`. It is always this one.
const NAME: &str = "admin";

/// The most `OpenDTU` says at once: for ten inverters it is a tenth.
const REPORT: usize = 256 * 1024;

/// So often `OpenDTU` may not answer before it counts as gone.
const MISSES: u32 = 2;

/// The settings of the adapter.
#[derive(Clone, PartialEq)]
pub struct OpenDtuConfig {
    pub address: Address,
    /// The password of `OpenDTU`. Without it nothing can be set, and nothing be
    /// read either if `OpenDTU` is set up that way.
    pub password: Option<String>,
    /// Where the house is, to know when it is night there.
    pub site: Option<Site>,
    pub language: Lang,
    pub pace: Pace,
}

/// Without the password.
impl fmt::Debug for OpenDtuConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenDtuConfig")
            .field("address", &self.address)
            .field("has_password", &self.password.is_some())
            .field("site", &self.site)
            .field("language", &self.language)
            .field("pace", &self.pace)
            .finish()
    }
}

impl OpenDtuConfig {
    /// The usual settings for the `OpenDTU` at `address`.
    #[must_use]
    pub fn at(address: Address) -> Self {
        Self {
            address,
            password: None,
            site: None,
            language: Lang::En,
            pace: Pace::default(),
        }
    }
}

/// Why the adapter has not started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("there is nothing the inverters could run on")]
pub struct NoRuntime;

/// The inverters of an `OpenDTU`, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
#[derive(Debug)]
pub struct OpenDtu {
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
}

impl OpenDtu {
    /// Ask the `OpenDTU` in `config` and keep `home` up to date until it is
    /// stopped. It does not wait for `OpenDTU`.
    ///
    /// It runs on the tokio runtime this is called on.
    ///
    /// # Errors
    /// There is no such runtime.
    pub fn start(config: OpenDtuConfig, home: &Home) -> Result<Self, NoRuntime> {
        let runtime = Handle::try_current().map_err(|_| NoRuntime)?;
        let (stop, stopped) = oneshot::channel();
        let asker = Asker {
            board: Board::new(home.clone(), PLATFORM),
            seen: BTreeMap::new(),
            misses: 0,
            is_said: Vec::new(),
            config,
        };
        Ok(Self {
            stop,
            running: runtime.spawn(asker.run(stopped)),
        })
    }

    /// Stop asking, and wait until nothing of it runs any more. The inverters
    /// stay in the home and are not available.
    pub async fn stop(self) {
        let Self { stop, running } = self;
        // Nobody hears it if it has ended already.
        let _ = stop.send(());
        if let Err(error) = running.await {
            tracing::error!(
                target: LOG,
                "the inverters have ended: {error} — start your home again"
            );
        }
    }
}

/// An inverter that `OpenDTU` has.
#[derive(Default)]
struct Seen {
    /// What it has said last.
    last: Vec<Shown>,
    /// Since when it makes nothing, in seconds after 1970.
    good_night: Option<i64>,
    /// Whether the log says that it does not answer.
    is_said: bool,
}

struct Asker {
    config: OpenDtuConfig,
    board: Board,
    /// By serial number.
    seen: BTreeMap<String, Seen>,
    /// How often in a row `OpenDTU` has not answered.
    misses: u32,
    /// What the log says about `OpenDTU` since it has answered last.
    is_said: Vec<NoAnswer>,
}

impl OpenDtuConfig {
    fn login(&self) -> Option<Login> {
        let password = self.password.clone()?;
        Some(Login {
            name: NAME.to_owned(),
            password,
        })
    }
}

impl Asker {
    async fn run(mut self, mut stopped: oneshot::Receiver<()>) {
        tokio::select! {
            biased;
            _ = &mut stopped => {}
            // It ends when the home has stopped.
            ended = self.go_on() => {
                let _: Result<(), Refused> = ended;
            }
        }
        let _ = self.board.take_away("");
    }

    async fn go_on(&mut self) -> Result<(), Refused> {
        let mut pauses = Pauses::new(self.config.pace);
        loop {
            match self.look().await {
                Ok(inverters) => {
                    self.show(&inverters)?;
                    pauses.reset();
                    sleep(self.config.pace.poll).await;
                }
                Err(why) => {
                    self.miss(why)?;
                    sleep(pauses.grow()).await;
                }
            }
        }
    }

    /// Everything `OpenDTU` knows at the moment.
    async fn look(&self) -> Result<Vec<Inverter>, NoAnswer> {
        let mut all = self.ask("/api/livedata/status").await?;
        for inverter in &mut all {
            // Older versions say everything at once.
            if inverter.measures.is_none() {
                let path = format!("/api/livedata/status?inv={}", inverter.serial);
                let mut more = self.ask(&path).await?.into_iter();
                let this = more.find(|more| more.serial == inverter.serial);
                *inverter = this.ok_or(NoAnswer::Strange)?;
            }
        }
        Ok(all)
    }

    /// One question at a time: `OpenDTU` runs on a small computer.
    async fn ask(&self, path: &str) -> Result<Vec<Inverter>, NoAnswer> {
        let question = Question {
            path: path.to_owned(),
            login: self.config.login(),
            limit: REPORT,
            ..Question::default()
        };
        let answer = ask(&self.config.address, question, self.config.pace.answer).await?;
        inverters(&answer).ok_or(NoAnswer::Strange)
    }

    fn show(&mut self, all: &[Inverter]) -> Result<(), Refused> {
        self.misses = 0;
        if !self.is_said.is_empty() {
            self.is_said.clear();
            tracing::warn!(target: LOG, "OpenDTU at {} answers now", self.config.address);
        }
        let is_there = |serial: &String| all.iter().any(|inverter| inverter.serial == *serial);
        let gone: Vec<String> = self.seen.keys().cloned().collect();
        for serial in gone.into_iter().filter(|serial| !is_there(serial)) {
            self.seen.remove(&serial);
            self.board.take_away(&format!("{serial}_"))?;
        }
        for inverter in all {
            self.show_one(inverter)?;
        }
        Ok(())
    }

    fn show_one(&mut self, inverter: &Inverter) -> Result<(), Refused> {
        let now = self.board.home().clock().now().unix_timestamp();
        let mut seen = self.seen.remove(&inverter.serial).unwrap_or_default();
        let info = info(inverter);
        self.put(&info, &[reachable(inverter, self.config.language)], None)?;
        let can_be_set = self.config.password.is_some();
        let said = things(inverter, can_be_set, self.config.language);
        if inverter.is_reachable {
            let power = inverter.measures.as_ref().and_then(|says| says.power);
            let is_idle = !inverter.is_producing || power.is_some_and(|power| power <= 0.0);
            seen.good_night = is_idle.then_some(now);
            if std::mem::take(&mut seen.is_said) {
                let name = info.name.as_deref().unwrap_or(&inverter.serial);
                tracing::warn!(target: LOG, "the inverter {name} answers to OpenDTU now");
            }
            self.put(&info, &said, Some(&inverter.serial))?;
            seen.last = said;
        } else if may_sleep(self.config.site, seen.good_night, now) {
            // It gets up some time after the sun.
            seen.good_night.get_or_insert(now);
            // What it had made is in the last thing it has said, or OpenDTU
            // remembers it.
            let mut last = if seen.last.is_empty() {
                said
            } else {
                seen.last.clone()
            };
            for shown in &mut last {
                *shown = shown.asleep();
            }
            self.put(&info, &last, Some(&inverter.serial))?;
        } else {
            let (serial, reachable) = (
                &inverter.serial,
                format!("{}_{REACHABLE_ID}", inverter.serial),
            );
            let prefix = format!("{serial}_");
            self.board
                .take_away_if(|id| id.starts_with(&prefix) && id != reachable)?;
            if !seen.is_said && inverter.is_asked {
                seen.is_said = true;
                tracing::warn!(
                    target: LOG,
                    "the inverter {} does not answer to OpenDTU — check that it has sun and that \
                     its cable is plugged in",
                    info.name.as_deref().unwrap_or(serial)
                );
            }
        }
        self.seen.insert(inverter.serial.clone(), seen);
        Ok(())
    }

    /// Show `things`. The limit among them is that of the inverter `serial`.
    fn put(
        &mut self,
        info: &DeviceInfo,
        things: &[Shown],
        serial: Option<&String>,
    ) -> Result<(), Refused> {
        for shown in things {
            if shown.state.is_none() && !self.board.has(&shown.thing) {
                continue;
            }
            let state = shown.state.as_deref();
            let more = shown.more.clone();
            let is_limit =
                |serial: &&String| shown.thing.unique_id == format!("{serial}_{LIMIT_ID}");
            let serial = serial.filter(is_limit);
            let way = serial.map(|serial| -> Arc<dyn Control> {
                Arc::new(Way {
                    address: self.config.address.clone(),
                    login: self.config.login(),
                    within: self.config.pace.answer,
                    serial: serial.clone(),
                })
            });
            self.board.show_with(info, &shown.thing, state, more, way)?;
        }
        Ok(())
    }

    /// `OpenDTU` has not answered.
    fn miss(&mut self, why: NoAnswer) -> Result<(), Refused> {
        self.misses = self.misses.saturating_add(1);
        if self.misses < MISSES {
            return Ok(());
        }
        self.board.take_away("")?;
        if !self.is_said.contains(&why) {
            self.is_said.push(why);
            let address = &self.config.address;
            match why {
                NoAnswer::Locked => tracing::warn!(
                    target: LOG,
                    "OpenDTU at {address} wants its password — write it into the settings of \
                     your home, or allow everybody to look in the settings of OpenDTU"
                ),
                NoAnswer::Silence => tracing::warn!(
                    target: LOG,
                    "OpenDTU at {address} does not answer — check that it has power"
                ),
                NoAnswer::Strange | NoAnswer::Refused => tracing::warn!(
                    target: LOG,
                    "what answers at {address} is no OpenDTU that your home understands — check \
                     the address"
                ),
            }
        }
        Ok(())
    }
}

fn info(inverter: &Inverter) -> DeviceInfo {
    let Inverter { serial, name, .. } = inverter;
    let name = name.clone();
    DeviceInfo {
        identifiers: vec![(PLATFORM.to_owned(), serial.clone())],
        name: Some(name.unwrap_or_else(|| format!("Hoymiles {serial}"))),
        manufacturer: Some("Hoymiles".to_owned()),
        serial_number: Some(serial.clone()),
        ..DeviceInfo::default()
    }
}

/// The way to the limit of an inverter.
struct Way {
    address: Address,
    login: Option<Login>,
    within: Duration,
    serial: String,
}

impl Control for Way {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let Command::Number(percent) = command else {
                return Err(ControlError::NotSupported);
            };
            let order = Question {
                path: "/api/limit/config".to_owned(),
                is_order: true,
                form: limit(&self.serial, percent),
                login: self.login.clone(),
                limit: REPORT,
            };
            let answer = ask(&self.address, order, self.within).await?;
            if is_taken(&answer) {
                Ok(())
            } else {
                Err(NoAnswer::Refused.into())
            }
        })
    }
}
