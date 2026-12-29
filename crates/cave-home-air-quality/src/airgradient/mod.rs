// SPDX-License-Identifier: Apache-2.0
//! Monitors of `AirGradient` in the running home (ADR-019).
//!
//! A monitor is asked over HTTP in the network of the house, as Home Assistant
//! 2026.12.3 asks it (`components/airgradient`, library `airgradient` 0.11.0, MIT),
//! and `tests/airgradient/original.rs` compares the two. Nothing is set in it.
//!
//! ```no_run
//! use cave_home_air_quality::airgradient::{Monitor, MonitorConfig};
//! use cave_home_energy::Address;
//! use cave_home_hub::{Home, HomeConfig};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let home = Home::start(HomeConfig { data_dir: "/var/lib/cave-home".into() })?;
//! let config = MonitorConfig {
//!     name: Some("Bedroom".to_owned()),
//!     ..MonitorConfig::at(Address::read("192.0.2.50", 80)?)
//! };
//! let monitor = Monitor::start(config, &home)?;
//! // … `sensor.bedroom_carbon_dioxide` is in `home.states()` a moment later.
//! monitor.stop().await;
//! home.stop().await?;
//! # Ok(())
//! # }
//! ```
//!
//! # What the home gets
//!
//! A device, and a sensor for each thing that the monitor has said once. The unique
//! ids are its serial number, `-` and one of `pm01`, `pm02`, `pm10`, `pm003`,
//! `temperature`, `humidity`, `co2`, `tvoc`, `nitrogen_index`, `battery_percentage`:
//! those of Home Assistant that are on without somebody asking for them. `air` is
//! ours, one of the six words of [`AirCategory`](crate::AirCategory) for the carbon
//! dioxide, with an `advice` for the family.

mod message;
mod things;

use cave_home_energy::http::{NoAnswer, Question, ask};
use cave_home_energy::{Address, Board, Lang, Pace, Pauses, tidy};
use cave_home_hub::{DeviceInfo, Home, Refused};
use message::{Form, Measures, REPORT};
use std::time::Duration;
use things::things;
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};

const LOG: &str = "cave_home_air_quality";
const PLATFORM: &str = "airgradient";
const MAKER: &str = "AirGradient";

/// So often Home Assistant asks a monitor.
pub const EVERY: Duration = Duration::from_secs(60);

/// So long a monitor may miss every question before it counts as gone.
///
/// It misses some now and then, and when it starts again with new software. A rule that
/// tells somebody of bad air would tell it once more after each time.
pub const SILENT_AFTER: Duration = Duration::from_secs(3 * 60);

/// The settings of one monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorConfig {
    pub address: Address,
    /// What the household calls it. Without it, it has the name of its model.
    pub name: Option<String>,
    pub language: Lang,
    pub pace: Pace,
    /// See [`SILENT_AFTER`].
    pub silent_after: Duration,
}

impl MonitorConfig {
    /// The usual settings for the monitor at `address`.
    #[must_use]
    pub fn at(address: Address) -> Self {
        Self {
            address,
            name: None,
            language: Lang::En,
            pace: Pace {
                poll: EVERY,
                ..Pace::default()
            },
            silent_after: SILENT_AFTER,
        }
    }

    /// Whether one counts as gone that has answered `so_long` ago.
    fn is_gone(&self, so_long: Duration) -> bool {
        so_long >= self.pace.poll + self.silent_after
    }
}

/// Why the adapter has not started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("there is nothing the monitor could run on")]
pub struct NoRuntime;

/// A monitor in the home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well, some time
/// later.
#[derive(Debug)]
pub struct Monitor {
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
}

impl Monitor {
    /// Ask the monitor in `config` and keep `home` up to date until it is stopped. It
    /// does not wait for the monitor.
    ///
    /// It runs on the tokio runtime this is called on.
    ///
    /// # Errors
    /// There is no such runtime.
    pub fn start(config: MonitorConfig, home: &Home) -> Result<Self, NoRuntime> {
        let runtime = Handle::try_current().map_err(|_| NoRuntime)?;
        let (stop, stopped) = oneshot::channel();
        let asker = Asker {
            board: Board::new(home.clone(), PLATFORM),
            config,
            form: Form::Older,
            serial: None,
            heard: None,
            is_said: Vec::new(),
        };
        Ok(Self {
            stop,
            running: runtime.spawn(asker.run(stopped)),
        })
    }

    /// Stop asking, and wait until nothing of it runs any more. The sensors stay in the
    /// home and are not available.
    pub async fn stop(self) {
        let Self { stop, running } = self;
        // Nobody hears it if it has ended already.
        let _ = stop.send(());
        if let Err(error) = running.await {
            tracing::error!(
                target: LOG,
                "a monitor for the air has ended: {error} — start your home again"
            );
        }
    }
}

struct Asker {
    config: MonitorConfig,
    board: Board,
    /// How the monitor has answered last.
    form: Form,
    /// The one that has answered last.
    serial: Option<String>,
    /// And when.
    heard: Option<Instant>,
    /// What the log says since the last answer.
    is_said: Vec<NoAnswer>,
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
                Ok(measures) => {
                    self.show(&measures)?;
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

    /// What the monitor says now. One that does not know the question is asked in the
    /// other form.
    async fn look(&mut self) -> Result<Measures, NoAnswer> {
        match self.ask(self.form).await {
            Err(NoAnswer::Refused) => {
                let other = self.form.other();
                let answer = self.ask(other).await?;
                self.form = other;
                Ok(answer)
            }
            answer => answer,
        }
    }

    async fn ask(&self, form: Form) -> Result<Measures, NoAnswer> {
        let question = Question {
            path: form.path().to_owned(),
            limit: REPORT,
            ..Question::default()
        };
        let answer = ask(&self.config.address, question, self.config.pace.answer).await?;
        Measures::read(form, &answer).ok_or(NoAnswer::Strange)
    }

    fn show(&mut self, measures: &Measures) -> Result<(), Refused> {
        self.heard = Some(Instant::now());
        self.is_said.clear();
        let before = self.serial.replace(measures.serial.clone());
        if let Some(before) = before.filter(|before| *before != measures.serial) {
            self.board.take_away(&format!("{before}-"))?;
        }
        let device = self.device(measures);
        for shown in things(measures, self.config.language) {
            if shown.state.is_some() || self.board.has(&shown.thing) {
                let state = shown.state.as_deref();
                self.board.show(&device, &shown.thing, state, shown.more)?;
            }
        }
        Ok(())
    }

    fn device(&self, measures: &Measures) -> DeviceInfo {
        let serial = &measures.serial;
        let model = measures.model_name();
        let name = self.config.name.as_deref();
        DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), serial.clone())],
            connections: vec![("mac".to_owned(), serial.clone())],
            name: Some(name.or(model).unwrap_or(MAKER).to_owned()),
            manufacturer: Some(MAKER.to_owned()),
            model: model.map(str::to_owned),
            serial_number: Some(serial.clone()),
            sw_version: tidy(&measures.firmware),
            ..DeviceInfo::default()
        }
    }

    /// The monitor has not answered. If it has never done so, its address is wrong, say,
    /// and nobody waits.
    fn miss(&mut self, why: NoAnswer) -> Result<(), Refused> {
        let is_gone = |heard: Instant| self.config.is_gone(heard.elapsed());
        if !self.heard.is_none_or(is_gone) {
            return Ok(());
        }
        self.board.take_away("")?;
        if !self.is_said.contains(&why) {
            self.is_said.push(why);
            let address = &self.config.address;
            if why == NoAnswer::Silence {
                tracing::warn!(
                    target: LOG,
                    "the AirGradient monitor at {address} does not answer — check that it has \
                     power and is in your Wi-Fi"
                );
            } else {
                tracing::warn!(
                    target: LOG,
                    "what answers at {address} is no AirGradient monitor that your home \
                     understands — check the address, and update the monitor if it is one"
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{EVERY, MonitorConfig, SILENT_AFTER};
    use cave_home_energy::Address;
    use std::time::Duration;

    /// Also one that is asked only once in an hour.
    #[test]
    fn a_monitor_has_some_minutes_to_come_back() -> Result<(), Box<dyn std::error::Error>> {
        let mut config = MonitorConfig::at(Address::read("192.0.2.50", 80)?);
        assert_eq!(config.pace.poll, EVERY);
        for poll in [EVERY, Duration::from_secs(3600)] {
            config.pace.poll = poll;
            assert!(!config.is_gone(poll + Duration::from_secs(179)));
            assert!(config.is_gone(poll + SILENT_AFTER));
        }
        Ok(())
    }
}
