// SPDX-License-Identifier: Apache-2.0
//! Commands to the access point.
//!
//! For one thing there is one command on its way at a time, and behind it only
//! the newest one waits: whoever moves a slider wants the last place of the
//! finger, not every place it has been. All who have asked in the meantime get
//! the answer to the command that went out for them.
//!
//! What a value means is in the documentation
//! (<https://developer.eu.mybuildings.abb.com/fah_local/samples>).

use super::things::{mode_when_on, whites};
use super::time;
use crate::client::FreeAtHomeClient;
use crate::error::FreeAtHomeError;
use cave_home_free_home::{
    Channel, ChannelId, DatapointId, DeviceSerial, Function, Pairing, Value,
};
use cave_home_hub::command::{Climate, Color, Cover, HvacMode, Lock, Temperature, TurnOn, Valve};
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex as Turn, Notify, Semaphore};
use tokio::time::{Instant, timeout};

/// How many commands are on their way to the access point at once. "All lamps
/// off" is one for each lamp, and the access point is a small computer.
const AT_ONCE: usize = 4;

/// A request that fails sooner than this was on a connection that the access
/// point had closed, so it is made once more.
const STALE: Duration = Duration::from_secs(1);

/// How long a command may take until the access point has taken it, with the
/// time it waits for others.
const PATIENCE: Duration = Duration::from_secs(10);

/// So long after a command the access point may still say how a blind was
/// before.
const SETTLES_WITHIN: Duration = Duration::from_secs(3);

/// So long after a command a blind may move without anybody saying so. A large
/// awning takes about two minutes.
const LONGEST_WAY: Duration = Duration::from_secs(180);

/// The way of all commands to one access point.
pub struct Link {
    client: FreeAtHomeClient,
    /// Whether the access point was there when somebody looked last.
    is_up: AtomicBool,
    room: Semaphore,
    /// Told when a command has had no answer.
    pub troubled: Notify,
    /// Told when a button was pressed.
    pub pressed: Notify,
}

impl Link {
    pub fn new(client: FreeAtHomeClient) -> Self {
        Self {
            client,
            is_up: AtomicBool::new(false),
            room: Semaphore::new(AT_ONCE),
            troubled: Notify::new(),
            pressed: Notify::new(),
        }
    }

    /// Say whether the access point is there. While it is not, no command
    /// waits for it.
    pub fn is_up(&self, is_up: bool) {
        self.is_up.store(is_up, Ordering::SeqCst);
    }

    /// Write `value`. It is done when the access point has taken it. A command
    /// that `can_repeat` may reach it twice.
    async fn write(
        &self,
        (serial, channel): (&DeviceSerial, ChannelId),
        point: DatapointId,
        value: &str,
        can_repeat: bool,
    ) -> Result<(), ControlError> {
        let _room = self.room.acquire().await.map_err(|_| gone())?;
        if !self.is_up.load(Ordering::SeqCst) {
            return Err(gone());
        }
        let started = Instant::now();
        let write = || {
            self.client
                .set_datapoint(serial.clone(), channel, point, value)
        };
        let mut answer = write().await;
        if matches!(answer, Err(FreeAtHomeError::Http(_)))
            && can_repeat
            && started.elapsed() < STALE
        {
            answer = write().await;
        }
        answer.map_err(|error| match error {
            FreeAtHomeError::Refused(_) => {
                tracing::debug!(target: super::LOG, "a command was refused: {error}");
                refused()
            }
            // Nobody knows what it has done.
            FreeAtHomeError::Failed(_) | FreeAtHomeError::Decode(_) => {
                tracing::debug!(target: super::LOG, "a command has failed: {error}");
                self.troubled.notify_one();
                ControlError::Unreachable("free@home could not carry out the command".to_owned())
            }
            error => {
                tracing::debug!(target: super::LOG, "a command has had no answer: {error}");
                self.troubled.notify_one();
                gone()
            }
        })
    }
}

fn gone() -> ControlError {
    ControlError::Unreachable("free@home is not responding".to_owned())
}

fn refused() -> ControlError {
    ControlError::Unreachable("free@home has refused the command".to_owned())
}

/// What a channel takes commands for, and where.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    serial: DeviceSerial,
    channel: ChannelId,
    function: Function,
    inputs: Vec<(Pairing, DatapointId)>,
    /// The warmest and the coldest white of a lamp, in kelvin.
    whites: Option<(f64, f64)>,
    /// Where a valve is set. A channel can have two of them.
    valve: Option<Pairing>,
}

impl Target {
    pub fn new(serial: &DeviceSerial, channel: &Channel) -> Self {
        let points = channel.datapoints().iter();
        Self {
            serial: serial.clone(),
            channel: channel.id(),
            function: channel.function(),
            inputs: points
                .filter(|point| point.id.is_input())
                .filter_map(|point| Some((point.pairing?, point.id)))
                .collect(),
            whites: whites(channel),
            valve: None,
        }
    }

    /// The valve of the channel that is set at `pairing`.
    pub const fn valve(mut self, pairing: Pairing) -> Self {
        self.valve = Some(pairing);
        self
    }
}

/// What somebody wants of a thing.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    On,
    Off,
    /// In percent, from 1.
    Brightness(u8),
    /// In kelvin.
    White(u32),
    Open,
    Close,
    Stop,
    /// How far it is to be open, in percent.
    Position(u8),
    Slats(u8),
    Temperature(f64),
    Eco(bool),
    Lock,
    Unlock,
    Press,
    /// How far a valve is to be open, in percent.
    Valve(u8),
}

/// The commands for a thing that take the place of each other.
#[derive(Default)]
struct Lane {
    /// The newest wish and its number.
    newest: Mutex<(u64, Option<(Pairing, Value)>)>,
    /// Held while a command is on its way: the number up to which wishes have
    /// had an answer, and the last answer.
    wire: Turn<(u64, Option<Result<(), ControlError>>)>,
}

/// What is known about how a blind moves.
#[derive(Default)]
struct Motion {
    /// The access point says that it does.
    is_shown: bool,
    /// How often somebody has asked it to.
    count: u64,
    /// The times it was asked that may still move it, the last one at the end.
    asks: Vec<Ask>,
    /// How often the access point has said that it stands still.
    stands: u64,
    /// The last stop, until the access point says that it stands still.
    stopped: Option<Stopped>,
}

/// The access point has taken a stop.
struct Stopped {
    /// How often somebody had asked the blind to move when it was sent.
    count: u64,
    at: Instant,
}

/// Somebody has asked a blind to move.
struct Ask {
    number: u64,
    at: Instant,
    /// Whether the access point has said since that it moves.
    has_started: bool,
}

impl Motion {
    /// Somebody asks it to move. Returns the number of that.
    fn ask(&mut self) -> u64 {
        self.count += 1;
        self.asks.retain(|ask| ask.at.elapsed() < LONGEST_WAY);
        self.asks.push(Ask {
            number: self.count,
            at: Instant::now(),
            has_started: false,
        });
        self.count
    }

    /// The access point has done what was asked with this `number`.
    fn is_taken(&mut self, number: u64) {
        self.asks.retain(|ask| ask.number >= number);
    }

    /// It has not, and everything is as if nobody had asked.
    fn is_refused(&mut self, number: u64) {
        self.asks.retain(|ask| ask.number != number);
    }

    /// The access point has taken a stop that was sent when these were the
    /// numbers of `count` and `stands`. Somebody may have it move again already.
    fn is_stopped(&mut self, count: u64, stands: u64) {
        if self.stands == stands {
            let at = Instant::now();
            self.stopped = Some(Stopped { count, at });
        } else {
            // It has said so before the answer was there.
            self.asks.retain(|ask| ask.number > count);
        }
    }

    /// The access point has said how it is.
    fn is_told(&mut self, moves: bool) {
        self.is_shown = moves;
        if moves {
            for ask in &mut self.asks {
                ask.has_started = true;
            }
            return;
        }
        self.stands += 1;
        let stopped = self.stopped.take().map_or(0, |stopped| stopped.count);
        self.asks.retain(|ask| {
            let is_over = ask.has_started || ask.at.elapsed() >= SETTLES_WITHIN;
            ask.number > stopped && !is_over
        });
    }

    /// Whether it may move, so that a stop is no step of the slats. Whoever
    /// stops it again after a while may see that it goes on.
    fn may_move(&self) -> bool {
        let is_stopped = self.stopped.as_ref().is_some_and(|stopped| {
            let is_asked_since = self.asks.iter().any(|ask| ask.number > stopped.count);
            !is_asked_since && stopped.at.elapsed() < SETTLES_WITHIN
        });
        let mut asks = self.asks.iter();
        let is_on_its_way = asks.any(|ask| ask.at.elapsed() < LONGEST_WAY);
        !is_stopped && (self.is_shown || is_on_its_way)
    }
}

/// The way from the home to one thing.
pub struct Way {
    link: Arc<Link>,
    pub target: Target,
    /// On, off and how bright; or up, down, stop and how far.
    main: Lane,
    /// The slats of a blind, the white of a lamp, or the temperature of a
    /// thermostat.
    fine: Lane,
    eco: Lane,
    motion: Mutex<Motion>,
    /// Held while a stop is on its way.
    stopping: Turn<()>,
    /// How the home shows the thing.
    state: Mutex<String>,
    /// When the button was pressed, until the home shows it.
    pressed: Mutex<Option<String>>,
}

impl Way {
    pub fn new(link: Arc<Link>, target: Target) -> Self {
        Self {
            link,
            target,
            main: Lane::default(),
            fine: Lane::default(),
            eco: Lane::default(),
            motion: Mutex::default(),
            stopping: Turn::default(),
            state: Mutex::default(),
            pressed: Mutex::default(),
        }
    }

    /// The home shows the thing as `state` from now on.
    pub fn is_shown(&self, state: &str) {
        self.motion
            .lock()
            .is_told(["opening", "closing"].contains(&state));
        state.clone_into(&mut self.state.lock());
    }

    /// When the button was pressed, if the home does not show it yet.
    pub fn take_press(&self) -> Option<String> {
        self.pressed.lock().take()
    }

    /// Stop the blind. Several stops within a moment are one: to a blind that
    /// stands still it would be one step of the slats.
    async fn stop(&self) -> Result<(), ControlError> {
        // Whoever comes second learns first what has become of the first one.
        let _turn = self.stopping.lock().await;
        let (count, stands) = {
            let motion = self.motion.lock();
            if !motion.may_move() {
                return Ok(());
            }
            (motion.count, motion.stands)
        };
        self.ask(&Wish::Stop).await?;
        self.motion.lock().is_stopped(count, stands);
        Ok(())
    }

    /// Have the lamp go on as `wanted`. What else there is in it the home does
    /// not ask of a lamp of free@home, which does not say that it can do it.
    async fn turn_on(&self, wanted: &TurnOn) -> Result<(), ControlError> {
        let white = match wanted.color {
            None => None,
            Some(Color::Kelvin(kelvin)) => Some(Wish::White(kelvin)),
            Some(_) => return Err(ControlError::NotSupported),
        };
        // The brightness switches the lamp on, and the white does not have to.
        let is_on = *self.state.lock() == "on";
        let first = match wanted.brightness {
            Some(brightness) => Some(Wish::Brightness(percent(brightness.get()))),
            None if is_on && white.is_some() => None,
            None => Some(Wish::On),
        };
        for wish in first.iter().chain(&white) {
            self.ask(wish).await?;
        }
        Ok(())
    }

    async fn move_cover(&self, command: Cover) -> Result<(), ControlError> {
        let wish = match command {
            Cover::Open => Wish::Open,
            Cover::Close => Wish::Close,
            Cover::Stop => return self.stop().await,
            Cover::Position(open) => Wish::Position(open.get()),
            Cover::OpenTilt => Wish::Slats(100),
            Cover::CloseTilt => Wish::Slats(0),
            Cover::TiltPosition(open) => Wish::Slats(open.get()),
            // They are where they shall be at once.
            Cover::StopTilt => return Err(ControlError::NotSupported),
        };
        self.ask(&wish).await
    }

    async fn set_climate(&self, command: Climate) -> Result<(), ControlError> {
        let wish = match command {
            Climate::On(_) => Wish::On,
            Climate::Off => Wish::Off,
            Climate::Mode(mode) => self.target.mode(mode)?,
            Climate::Temperature {
                to: Temperature::To(degrees),
                mode,
            } => {
                if let Some(mode) = mode {
                    self.ask(&self.target.mode(mode)?).await?;
                }
                Wish::Temperature(degrees)
            }
            Climate::Preset(preset) => Wish::Eco(preset == "eco"),
            Climate::Temperature { .. }
            | Climate::Humidity(_)
            | Climate::FanMode(_)
            | Climate::SwingMode(_)
            | Climate::SwingHorizontalMode(_) => return Err(ControlError::NotSupported),
        };
        self.ask(&wish).await
    }

    /// A press that the access point has taken is what the button has to show.
    async fn press(&self) -> Result<(), ControlError> {
        self.ask(&Wish::Press).await?;
        *self.pressed.lock() = Some(time::now());
        self.link.pressed.notify_one();
        Ok(())
    }

    /// Ask for `wish`. It is done when the access point has taken it.
    async fn ask(&self, wish: &Wish) -> Result<(), ControlError> {
        let (pairing, value) = self.target.command(wish)?;
        if let Wish::Open | Wish::Close | Wish::Position(_) = wish {
            return self.move_to(pairing, value).await;
        }
        match wish {
            // Every press counts.
            Wish::Press => self.write(pairing, &value, false).await,
            Wish::Slats(_) | Wish::White(_) | Wish::Temperature(_) => {
                self.in_turn(&self.fine, pairing, value).await
            }
            Wish::Eco(_) => self.in_turn(&self.eco, pairing, value).await,
            _ => self.in_turn(&self.main, pairing, value).await,
        }
    }

    /// Have the blind move. If the access point refuses, it goes on as before.
    async fn move_to(&self, pairing: Pairing, value: Value) -> Result<(), ControlError> {
        let number = self.motion.lock().ask();
        let answer = self.in_turn(&self.main, pairing, value).await;
        // Without an answer nobody knows whether it moves.
        if answer.is_ok() {
            self.motion.lock().is_taken(number);
        } else if answer == Err(refused()) {
            self.motion.lock().is_refused(number);
        }
        answer
    }

    async fn in_turn(
        &self,
        lane: &Lane,
        pairing: Pairing,
        value: Value,
    ) -> Result<(), ControlError> {
        let number = {
            let mut newest = lane.newest.lock();
            newest.0 += 1;
            newest.1 = Some((pairing, value));
            newest.0
        };
        let mut wire = lane.wire.lock().await;
        if let Some(answer) = wire.1.as_ref().filter(|_| wire.0 >= number) {
            return answer.clone();
        }
        let (newest, wanted) = *lane.newest.lock();
        let (pairing, value) = wanted.ok_or(ControlError::NotSupported)?;
        // A second stop would be a step.
        let can_repeat = pairing != Pairing::StopStep;
        let answer = self.write(pairing, &value, can_repeat).await;
        *wire = (newest, Some(answer.clone()));
        drop(wire);
        answer
    }

    async fn write(
        &self,
        pairing: Pairing,
        value: &Value,
        can_repeat: bool,
    ) -> Result<(), ControlError> {
        let Target {
            serial,
            channel,
            inputs,
            ..
        } = &self.target;
        let mut inputs = inputs.iter();
        let (_, point) = inputs
            .find(|(known, _)| *known == pairing)
            .ok_or(ControlError::NotSupported)?;
        let value = value.encode();
        self.link
            .write((serial, *channel), *point, &value, can_repeat)
            .await
    }
}

impl Target {
    /// What to ask of a thermostat that is to work in `mode`.
    fn mode(&self, mode: HvacMode) -> Result<Wish, ControlError> {
        match mode {
            HvacMode::Off => Ok(Wish::Off),
            mode if mode.word() == mode_when_on(self.function) => Ok(Wish::On),
            _ => Err(ControlError::NotSupported),
        }
    }

    /// What to write for `wish`, and where. Whether there is such a datapoint
    /// says [`Way::write`].
    fn command(&self, wish: &Wish) -> Result<(Pairing, Value), ControlError> {
        use Function as F;
        let part = |percent: u8| Value::Percent(percent.min(100));
        let command = match (self.function, wish) {
            (
                F::SwitchActuator | F::DimmingActuator | F::ColorTemperatureActuator,
                Wish::On | Wish::Off,
            ) => (Pairing::SwitchOnOff, Value::Bool(*wish == Wish::On)),
            // It switches the lamp on as well.
            (F::DimmingActuator | F::ColorTemperatureActuator, Wish::Brightness(percent)) => {
                (Pairing::SetBrightness, part(*percent))
            }
            (F::ColorTemperatureActuator, Wish::White(kelvin)) => {
                let (warmest, coldest) = self.whites.ok_or(ControlError::NotSupported)?;
                // The home asks only for whites between the two.
                let cold = (f64::from(*kelvin) - warmest) / (coldest - warmest) * 100.0;
                let percent = (0..=100)
                    .rev()
                    .find(|part| f64::from(*part) <= cold.round());
                (Pairing::SetColorTemperature, part(percent.unwrap_or(0)))
            }
            (F::ShutterActuator | F::BlindActuator | F::AtticBlindActuator, wish) => match wish {
                Wish::Open => (Pairing::MoveUpDown, Value::Bool(false)),
                Wish::Close => (Pairing::MoveUpDown, Value::Bool(true)),
                Wish::Stop => (Pairing::StopStep, Value::Bool(false)),
                Wish::Position(open) => (
                    Pairing::SetBlindPosition,
                    part(100_u8.saturating_sub(*open)),
                ),
                Wish::Slats(open) => (Pairing::SetSlatPosition, part(100_u8.saturating_sub(*open))),
                _ => return Err(ControlError::NotSupported),
            },
            (F::AwningActuator, Wish::Open) => (Pairing::SetBlindPosition, part(100)),
            (F::AwningActuator, Wish::Close) => (Pairing::SetBlindPosition, part(0)),
            (F::AwningActuator, Wish::Position(open)) => (Pairing::SetBlindPosition, part(*open)),
            (F::AwningActuator, Wish::Stop) => (Pairing::StopStep, Value::Bool(false)),
            (F::RoomTemperatureController | F::RadiatorThermostat, wish) => match wish {
                Wish::On | Wish::Off => (
                    Pairing::ControllerOnOffRequest,
                    Value::Bool(*wish == Wish::On),
                ),
                // In the steps it takes them in.
                Wish::Temperature(degrees) => (
                    Pairing::SetTargetTemperature,
                    Value::Temperature((degrees * 2.0).round() / 2.0),
                ),
                Wish::Eco(on) => (Pairing::EcoOnOff, Value::Bool(*on)),
                _ => return Err(ControlError::NotSupported),
            },
            (F::DoorOpener, Wish::Lock | Wish::Unlock) => {
                (Pairing::TimedStartStop, Value::Bool(*wish == Wish::Unlock))
            }
            (
                F::HeatingActuator | F::CoolingActuator | F::HeatingCoolingActuator,
                Wish::Valve(open),
            ) => (self.valve.ok_or(ControlError::NotSupported)?, part(*open)),
            (F::Trigger, Wish::Press) => (Pairing::TimedStartStop, Value::Bool(true)),
            _ => return Err(ControlError::NotSupported),
        };
        Ok(command)
    }
}

impl Control for Way {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let done = async move {
            match command {
                Command::TurnOn(wanted) => self.turn_on(&wanted).await,
                Command::TurnOff(_) => self.ask(&Wish::Off).await,
                Command::Cover(command) => self.move_cover(command).await,
                Command::Climate(command) => self.set_climate(command).await,
                Command::Lock(Lock::Lock, _) => self.ask(&Wish::Lock).await,
                Command::Lock(Lock::Unlock, _) => self.ask(&Wish::Unlock).await,
                Command::Press => self.press().await,
                Command::Valve(Valve::Position(open)) => self.ask(&Wish::Valve(open.get())).await,
                _ => Err(ControlError::NotSupported),
            }
        };
        Box::pin(async move {
            timeout(PATIENCE, done).await.unwrap_or_else(|_| {
                self.link.troubled.notify_one();
                Err(gone())
            })
        })
    }
}

/// The brightness in percent for one from 1 to 255. It is never 0, which would
/// switch the lamp off. The one a lamp has said comes back as it went.
fn percent(brightness: u8) -> u8 {
    let percent = (u32::from(brightness) * 200 + 255) / 510;
    u8::try_from(percent.max(1)).unwrap_or(100)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A blind that never says anything stands still some day.
    #[test]
    fn no_blind_moves_for_ever() {
        let mut motion = Motion::default();
        assert!(!motion.may_move());
        motion.ask();
        assert!(motion.may_move());
        let long_ago = Instant::now().checked_sub(LONGEST_WAY);
        let long_ago = long_ago.unwrap_or_else(Instant::now);
        motion.asks.iter_mut().for_each(|ask| ask.at = long_ago);
        assert!(!motion.may_move());
    }

    #[test]
    fn what_was_asked_before_is_not_kept() {
        let mut motion = Motion::default();
        for _ in 0..3 {
            let number = motion.ask();
            motion.is_taken(number);
        }
        let kept: Vec<_> = motion.asks.iter().map(|ask| ask.number).collect();
        assert_eq!(kept, [3]);
    }

    #[test]
    fn what_was_asked_long_ago_is_forgotten() {
        let mut motion = Motion::default();
        for _ in 0..3 {
            motion.ask();
        }
        let long_ago = Instant::now().checked_sub(LONGEST_WAY);
        let long_ago = long_ago.unwrap_or_else(Instant::now);
        motion.asks.iter_mut().for_each(|ask| ask.at = long_ago);
        let number = motion.ask();
        let kept: Vec<_> = motion.asks.iter().map(|ask| ask.number).collect();
        assert_eq!(kept, [number]);
    }
}
