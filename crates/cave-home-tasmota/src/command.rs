// SPDX-License-Identifier: Apache-2.0
//! What a device can be told to do.

use crate::device::Device;
use crate::light::{Color, HUE, LightKind, PERCENT, WHITE_TEMPERATURE};
use crate::message::Outgoing;
use crate::output::Output;
use std::ops::RangeInclusive;

/// Something a device can be told to do.
///
/// The documentation has two ways to switch an output, words and numbers. The
/// numbers are used, because versions of the firmware in other languages can
/// have other words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Switch the output on.
    On(Output),
    /// Switch the output off.
    Off(Output),
    /// Switch the output on if it is off, and off if it is on.
    Toggle(Output),
    /// The brightness of the light in percent, 0 to 100.
    ///
    /// 0 switches it off. Any other value switches it on, as the other values
    /// of a light do, unless the household has set that to be otherwise
    /// (`SetOption20`). To be sure that it is on, follow with
    /// [`Command::On`].
    Brightness(u8),
    /// The temperature of its white in mireds, 153 (cold) to 500 (warm).
    WhiteTemperature(u16),
    /// A color, and its brightness in percent, 0 to 100.
    Color {
        /// Hue 0 to 360, saturation 0 to 100.
        color: Color,
        /// In percent.
        brightness: u8,
    },
    /// The brightness of the channel for white in percent, 1 to 100.
    White(u8),
}

/// Why there is no message for a [`Command`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    /// The device has not said that it has this output.
    #[error("this device has no output {0}")]
    NoSuchOutput(Output),
    /// The device has not said that it is a light that can do this.
    #[error("the {0} of this device cannot be set")]
    NotAble(&'static str),
    /// The value is not one that the documentation gives.
    #[error("{what} can be {lowest} to {highest}, not {value}")]
    OutOfRange {
        /// The value of what.
        what: &'static str,
        /// The value.
        value: u16,
        /// The smallest it can be.
        lowest: u16,
        /// The largest it can be.
        highest: u16,
    },
}

impl Device {
    /// The message that tells the device to do this.
    ///
    /// It changes nothing here: [`Device::receive`] tells what the device has
    /// done when it says so.
    ///
    /// # Errors
    /// When the device cannot do it as far as it has said, or the value is
    /// outside of the documented range.
    pub fn command(&self, command: Command) -> Result<Outgoing, CommandError> {
        let switch = |output: Output, payload: &str| {
            if self.outputs().any(|own| own == output) {
                Ok((format!("POWER{output}"), payload.to_owned()))
            } else {
                Err(CommandError::NoSuchOutput(output))
            }
        };
        let (name, payload) = match command {
            Command::On(output) => switch(output, "1")?,
            Command::Off(output) => switch(output, "0")?,
            Command::Toggle(output) => switch(output, "2")?,
            Command::Brightness(brightness) => {
                self.expect_light("brightness", |_| true)?;
                let brightness = within("brightness", brightness, PERCENT)?;
                ("Dimmer".to_owned(), brightness.to_string())
            }
            Command::WhiteTemperature(temperature) => {
                self.expect_light("white temperature", LightKind::has_white_temperature)?;
                let temperature = within("white temperature", temperature, WHITE_TEMPERATURE)?;
                ("CT".to_owned(), temperature.to_string())
            }
            Command::Color { color, brightness } => {
                self.expect_light("color", LightKind::has_color)?;
                let hue = within("hue", color.hue, HUE)?;
                let saturation = within("saturation", color.saturation, PERCENT)?;
                let brightness = within("brightness", brightness, PERCENT)?;
                let payload = format!("{hue},{saturation},{brightness}");
                ("HSBColor".to_owned(), payload)
            }
            Command::White(brightness) => {
                self.expect_light("white", LightKind::has_white)?;
                let brightness = within("white", brightness, 1..=100)?;
                ("White".to_owned(), brightness.to_string())
            }
        };
        Ok(self.message(&name, payload))
    }

    /// An error unless it is a light of a kind that `is_able` to have its
    /// `what` set.
    fn expect_light(
        &self,
        what: &'static str,
        is_able: impl Fn(LightKind) -> bool,
    ) -> Result<(), CommandError> {
        match self.light() {
            Some(light) if is_able(light.kind) => Ok(()),
            _ => Err(CommandError::NotAble(what)),
        }
    }
}

/// `value` if it is in the documented `range`.
fn within(
    what: &'static str,
    value: impl Into<u16>,
    range: RangeInclusive<u16>,
) -> Result<u16, CommandError> {
    let value = value.into();
    if range.contains(&value) {
        return Ok(value);
    }
    Err(CommandError::OutOfRange {
        what,
        value,
        lowest: *range.start(),
        highest: *range.end(),
    })
}
