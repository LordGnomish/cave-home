// SPDX-License-Identifier: Apache-2.0
//! What the home asks of lamps and switches, as commands of their clusters.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cave_home_hub::command::{Color, Flash, TurnOff, TurnOn};
use cave_home_hub::{BoxFuture, Command, Control, ControlError, color};
use tokio::sync::Mutex;

use super::entities::{EFFECT_LOOP, EFFECT_OFF, IDENTIFY, LightKind, Thing, What, level};
use crate::color_control::{COLOR_CONTROL_CLUSTER_ID as COLOUR, ColorCommand};
use crate::level_control::{LEVEL_CONTROL_CLUSTER_ID as LEVEL, LevelCommand};
use crate::mesh::{Colour, Device, Eui64, Mesh, MeshError};
use crate::onoff::{ON_OFF_CLUSTER_ID as ON_OFF, OnOffCommand};

/// How long a lamp takes to get to a brightness or a colour if nobody says, in
/// tenths of a second. Ours: long enough not to be a jump.
const TRANSITION: u16 = 4;

/// `OnOff` and `CurrentLevel`.
const FIRST: u16 = 0x0000;
/// `MinLevel`, which is 0 for a lamp that does not have it (ZCL revision 8,
/// Table 3-56).
const LOWEST: u16 = 0x0002;

/// Color Loop Set (5.2.2.3.19).
const COLOR_LOOP_SET: u8 = 0x44;
/// Identify (3.5.2.3.1).
const IDENTIFY_FOR: u8 = 0x00;

/// How each lamp of a device was before it went off slowly, by endpoint. Whoever
/// asks something of a lamp holds its own until all of that is done: a lamp gets
/// several commands for one wish, and two wishes must not mix.
pub type Before = HashMap<u8, Arc<Mutex<Option<Bright>>>>;

/// How bright a lamp was.
#[derive(Clone, Copy)]
pub struct Bright {
    level: u8,
    /// When it is dark.
    dark: Instant,
}

/// The way to a lamp or a switch.
pub struct Lamp {
    mesh: Mesh,
    address: Eui64,
    endpoint: u8,
    kind: LightKind,
    before: Arc<Mutex<Option<Bright>>>,
}

/// What a lamp is told about its colour.
#[derive(Default)]
struct Look {
    /// Whether it is to run through its colours, or to stop that.
    is_looping: Option<bool>,
    colour: Option<ColorCommand>,
}

impl Lamp {
    /// The way to `thing`, if it can be switched.
    pub fn new(mesh: Mesh, device: &Device, thing: &Thing, before: &mut Before) -> Option<Self> {
        let kind = match thing.what {
            What::Light(kind) => kind,
            What::Switch => LightKind::default(),
            _ => return None,
        };
        Some(Self {
            mesh,
            address: device.address,
            endpoint: thing.endpoint,
            kind,
            before: before.entry(thing.endpoint).or_default().clone(),
        })
    }

    async fn send(&self, cluster: u16, id: u8, payload: &[u8]) -> Result<(), ControlError> {
        let sent = self
            .mesh
            .command(self.address, self.endpoint, cluster, id, payload)
            .await;
        sent.map_err(refused)
    }

    /// The value of an attribute that is a small number, if the lamp has it.
    async fn read(&self, cluster: u16, attribute: u16) -> Result<Option<u8>, ControlError> {
        let read = self
            .mesh
            .read(self.address, self.endpoint, cluster, &[attribute])
            .await;
        let values = match read {
            Err(MeshError::Refused) => return Ok(None),
            values => values.map_err(refused)?,
        };
        let value = values.first().and_then(|(_, value)| value.as_u64());
        Ok(value.and_then(|value| u8::try_from(value).ok()))
    }

    async fn switch(&self, command: OnOffCommand) -> Result<(), ControlError> {
        let payload = command.encode_payload();
        self.send(ON_OFF, command.command_id(), &payload).await
    }

    /// Bring it to a level, on or off with that ("with On/Off").
    async fn fade(&self, level: u8, time: u16) -> Result<(), ControlError> {
        let command = LevelCommand::MoveToLevel {
            level,
            transition_time: time,
            with_on_off: true,
        };
        let payload = command.encode_payload();
        self.send(LEVEL, command.command_id(), &payload).await
    }

    async fn turn_on(
        &self,
        wanted: TurnOn,
        before: &mut Option<Bright>,
    ) -> Result<(), ControlError> {
        let time = wanted.transition.map_or(TRANSITION, tenths);
        // First of all, so that nothing is done if a part of it cannot be.
        let look = self.look(&wanted, time)?;
        let to = match wanted.brightness {
            Some(brightness) if self.kind.dims => {
                *before = None;
                Some(level(brightness.get()))
            }
            _ => self.level_before(before).await?,
        };
        // On before the colour: a lamp that is off takes none (5.2.2.3.1).
        match to {
            Some(level) => self.fade(level, time).await?,
            None => self.switch(OnOffCommand::On).await?,
        }
        if let Some(is_looping) = look.is_looping.filter(|is_looping| !is_looping) {
            self.run_through_colours(is_looping).await?;
        }
        if let Some(command) = look.colour {
            let payload = command.encode_payload();
            self.send(COLOUR, command.command_id(), &payload).await?;
        }
        if look.is_looping == Some(true) {
            self.run_through_colours(true).await?;
        }
        if let Some(flash) = wanted.flash.filter(|_| self.kind.flashes) {
            self.flash(flash).await?;
        }
        self.look_again(wanted.transition);
        Ok(())
    }

    /// The commands for the colour and the effect.
    fn look(&self, wanted: &TurnOn, time: u16) -> Result<Look, ControlError> {
        let colour = self.kind.colour;
        let has_loop = colour.is_some_and(Colour::has_loop);
        let mut look = Look::default();
        if let Some(wanted) = wanted.color {
            let colour = colour.ok_or(ControlError::NotSupported)?;
            look.colour = Some(match wanted {
                Color::Kelvin(kelvin) if colour.has_temperature() => {
                    let mired = u16::try_from(color::kelvin_to_mired(kelvin)).unwrap_or(u16::MAX);
                    ColorCommand::MoveToColorTemperature {
                        color_temp_mireds: mired.max(colour.coldest).min(colour.warmest),
                        transition_time: time,
                    }
                }
                // 65536 is 1, and 0xfeff the most there is (5.2.2.2.1.4).
                Color::Xy(x, y) if colour.has_xy() => ColorCommand::MoveToColor {
                    color_x: nearest(x * 65_536.0, 0xfeff),
                    color_y: nearest(y * 65_536.0, 0xfeff),
                    transition_time: time,
                },
                // 254 is the whole circle and all of the saturation
                // (5.2.2.2.1.1, 5.2.2.2.1.2).
                Color::Hs(hue, saturation) if colour.has_hs() => {
                    ColorCommand::MoveToHueAndSaturation {
                        hue: nearest(hue / 360.0 * 254.0, 254),
                        saturation: nearest(saturation / 100.0 * 254.0, 254),
                        transition_time: time,
                    }
                }
                _ => return Err(ControlError::NotSupported),
            });
            // Nothing but this ends it (5.2.2.3.1).
            look.is_looping = has_loop.then_some(false);
        }
        match wanted.effect.as_deref() {
            None => {}
            Some(EFFECT_LOOP) if has_loop => look.is_looping = Some(true),
            Some(EFFECT_OFF) if has_loop => look.is_looping = Some(false),
            Some(_) => return Err(ControlError::NotSupported),
        }
        Ok(look)
    }

    /// Have it run through its colours from the one it has, in the direction
    /// and at the speed it is set to, or stop that.
    async fn run_through_colours(&self, start: bool) -> Result<(), ControlError> {
        const UPDATE_ACTION: u8 = 0x01;
        // Table 5.25: from its colour, or not at all.
        let action = if start { 0x02 } else { 0x00 };
        let payload = [UPDATE_ACTION, action, 0, 0, 0, 0, 0];
        self.send(COLOUR, COLOR_LOOP_SET, &payload).await
    }

    /// Have it identify itself for so many seconds, which for a lamp is to
    /// flash twice a second (3.5.2.2.1). The effects of Trigger Effect would be
    /// finer, but a lamp need not have them (Table 3-32).
    async fn flash(&self, flash: Flash) -> Result<(), ControlError> {
        let seconds = match flash {
            Flash::Short => 1,
            Flash::Long => 15,
        };
        self.send(IDENTIFY, IDENTIFY_FOR, &[seconds, 0]).await
    }

    /// It does not flash when it goes off: what would be seen of it depends on
    /// which of the two the lamp does first.
    async fn turn_off(
        &self,
        wanted: TurnOff,
        before: &mut Option<Bright>,
    ) -> Result<(), ControlError> {
        let Some(transition) = wanted.transition.filter(|_| self.kind.dims) else {
            return self.switch(OnOffCommand::Off).await;
        };
        let is_on = self.read(ON_OFF, FIRST).await? != Some(0);
        let level = match *before {
            // It is on the way already.
            Some(before) if Instant::now() < before.dark => Some(before.level),
            _ => self.read(LEVEL, FIRST).await?,
        };
        let Some(level) = level.filter(|_| is_on) else {
            return self.switch(OnOffCommand::Off).await;
        };
        // It goes off when it is at its lowest level, and that then is the one
        // it goes on with (3.10.2.1.1, 3.10.2.1.2). So the hub has to know how
        // bright it was.
        let lowest = self.read(LEVEL, LOWEST).await?.unwrap_or(0);
        self.fade(lowest, tenths(transition)).await?;
        let dark = Instant::now() + transition;
        *before = Some(Bright { level, dark });
        self.look_again(Some(transition));
        Ok(())
    }

    /// The level a lamp had before it went off slowly. `None` if it did not, or
    /// if somebody else has given it another one since.
    async fn level_before(&self, kept: &mut Option<Bright>) -> Result<Option<u8>, ControlError> {
        let Some(before) = *kept else {
            return Ok(None);
        };
        let is_ours = Instant::now() < before.dark || {
            let lowest = self.read(LEVEL, LOWEST).await?.unwrap_or(0);
            let now = self.read(LEVEL, FIRST).await?;
            now.is_some_and(|now| now <= lowest)
        };
        *kept = None;
        Ok(is_ours.then_some(before.level))
    }

    /// What it says at once is how it is on the way.
    fn look_again(&self, transition: Option<Duration>) {
        if let Some(transition) = transition {
            self.mesh
                .look_after(self.address, self.endpoint, transition);
        }
    }
}

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let mut before = self.before.lock().await;
            match command {
                Command::TurnOn(wanted) => self.turn_on(wanted, &mut before).await,
                Command::TurnOff(wanted) => self.turn_off(wanted, &mut before).await,
                _ => Err(ControlError::NotSupported),
            }
        })
    }
}

pub fn refused(error: MeshError) -> ControlError {
    match error {
        MeshError::Refused => ControlError::NotSupported,
        error => ControlError::Unreachable(error.to_string()),
    }
}

/// A time as the clusters have it, in tenths of a second. 0xffff is not a time
/// (3.10.2.3.1.2).
fn tenths(time: Duration) -> u16 {
    u16::try_from(time.as_millis() / 100).map_or(0xfffe, |tenths| tenths.min(0xfffe))
}

/// The whole number next to `value`, from 0 to `most`.
pub fn nearest<T: Copy + Default + Into<f64> + std::str::FromStr>(value: f64, most: T) -> T {
    // Written and read, because a cast says nothing about what is beyond.
    let text = format!("{:.0}", value.clamp(0.0, most.into()));
    text.parse().unwrap_or_default()
}
