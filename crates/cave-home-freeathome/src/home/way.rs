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

use super::things::mode_when_on;
use crate::client::FreeAtHomeClient;
use crate::error::FreeAtHomeError;
use cave_home_free_home::{
    Channel, ChannelId, DatapointId, DeviceSerial, Function, Pairing, Value,
};
use cave_home_hub::{BoxFuture, Command, Control, ControlError};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex as Turn, Notify, Semaphore};
use tokio::time::Instant;

/// How many commands are on their way to the access point at once. "All lamps
/// off" is one for each lamp, and the access point is a small computer.
const AT_ONCE: usize = 4;

/// A request that fails sooner than this was on a connection that the access
/// point had closed, so it is made once more.
const STALE: Duration = Duration::from_secs(1);

/// So long after a command to move, a blind is taken for one that moves even
/// if nobody has said so yet.
const STARTS_WITHIN: Duration = Duration::from_secs(3);

/// The way of all commands to one access point.
pub struct Link {
    client: FreeAtHomeClient,
    /// Whether the access point was there when somebody looked last.
    is_up: AtomicBool,
    room: Semaphore,
    /// Told when a command has had no answer.
    pub troubled: Notify,
}

impl Link {
    pub fn new(client: FreeAtHomeClient) -> Self {
        Self {
            client,
            is_up: AtomicBool::new(false),
            room: Semaphore::new(AT_ONCE),
            troubled: Notify::new(),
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
            FreeAtHomeError::Refused(_) | FreeAtHomeError::Decode(_) => {
                tracing::debug!(target: super::LOG, "a command was refused: {error}");
                ControlError::Unreachable("free@home has refused the command".to_owned())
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

/// What a channel takes commands for, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    serial: DeviceSerial,
    channel: ChannelId,
    function: Function,
    inputs: Vec<(Pairing, DatapointId)>,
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
        }
    }
}

/// What somebody wants of a thing.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    On,
    Off,
    /// In percent, from 1.
    Brightness(u8),
    Open,
    Close,
    Stop,
    /// How far it is to be open, in percent.
    Position(u8),
    Slats(u8),
    Temperature(f64),
    Mode(String),
    Eco(bool),
    Lock,
    Unlock,
    Press,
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

/// The way from the home to one thing.
pub struct Way {
    link: Arc<Link>,
    pub target: Target,
    /// On, off and how bright; or up, down, stop and how far.
    main: Lane,
    /// The slats of a blind, or the temperature of a thermostat.
    fine: Lane,
    eco: Lane,
    /// When somebody wanted a blind to move last.
    moved_at: Mutex<Option<Instant>>,
    /// Whether a blind that moved last was closing.
    pub was_closing: AtomicBool,
}

impl Way {
    pub fn new(link: Arc<Link>, target: Target) -> Self {
        Self {
            link,
            target,
            main: Lane::default(),
            fine: Lane::default(),
            eco: Lane::default(),
            moved_at: Mutex::default(),
            was_closing: AtomicBool::new(false),
        }
    }

    /// Whether somebody has just asked the blind to move.
    pub fn is_about_to_move(&self) -> bool {
        self.moved_at
            .lock()
            .is_some_and(|at| at.elapsed() < STARTS_WITHIN)
    }

    /// Ask for `wish`. It is done when the access point has taken it.
    pub async fn ask(&self, wish: &Wish) -> Result<(), ControlError> {
        let (pairing, value) = self.target.command(wish)?;
        let moves = match wish {
            Wish::Open | Wish::Close | Wish::Position(_) => Some(Some(Instant::now())),
            Wish::Stop => Some(None),
            _ => None,
        };
        if let Some(at) = moves {
            *self.moved_at.lock() = at;
        }
        match wish {
            // Every press counts.
            Wish::Press => self.write(pairing, &value, false).await,
            Wish::Slats(_) | Wish::Temperature(_) => self.in_turn(&self.fine, pairing, value).await,
            Wish::Eco(_) => self.in_turn(&self.eco, pairing, value).await,
            _ => self.in_turn(&self.main, pairing, value).await,
        }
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
        let answer = self.write(pairing, &value, true).await;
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
                Wish::Mode(mode) if mode == "off" => {
                    (Pairing::ControllerOnOffRequest, Value::Bool(false))
                }
                Wish::Mode(mode) if mode == mode_when_on(self.function) => {
                    (Pairing::ControllerOnOffRequest, Value::Bool(true))
                }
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
            (F::Trigger, Wish::Press) => (Pairing::TimedStartStop, Value::Bool(true)),
            _ => return Err(ControlError::NotSupported),
        };
        Ok(command)
    }
}

impl Control for Way {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let mut inputs = self.target.inputs.iter();
            let can_dim = inputs.any(|(pairing, _)| *pairing == Pairing::SetBrightness);
            let wish = match command {
                Command::TurnOn { brightness, .. } => brightness
                    .filter(|_| can_dim)
                    .map_or(Wish::On, |brightness| {
                        Wish::Brightness(percent(brightness.get()))
                    }),
                Command::TurnOff => Wish::Off,
            };
            self.ask(&wish).await
        })
    }
}

/// The brightness in percent for one from 1 to 255. It is never 0, which would
/// switch the lamp off. The one a lamp has said comes back as it went.
fn percent(brightness: u8) -> u8 {
    let percent = (u32::from(brightness) * 200 + 255) / 510;
    u8::try_from(percent.max(1)).unwrap_or(100)
}
