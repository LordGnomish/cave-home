// SPDX-License-Identifier: Apache-2.0
//! What a device can be asked for, by the kind of device.
//!
//! The kinds and what there is to ask of them are those of Home Assistant,
//! release 2026.5.2 (`components/<domain>/__init__.py`). An adapter gets them
//! through its [`Control`](crate::Control), checked and in the form its device
//! has said it knows: see [`crate::feature`] for how it says that.

use std::num::NonZeroU8;
use std::time::Duration;

/// What the home asks of a device.
///
/// An entity is only asked for what its domain has: a light and a switch for
/// [`TurnOn`] and [`TurnOff`], a cover for [`Cover`]. So an adapter matches the
/// kinds it adds and answers
/// [`NotSupported`](crate::ControlError::NotSupported) to all others, which
/// never come:
///
/// ```
/// use cave_home_hub::ControlError;
/// use cave_home_hub::command::{Command, Cover};
///
/// /// What the motor of this blind understands.
/// fn word(command: &Command) -> Result<String, ControlError> {
///     let Command::Cover(command) = command else {
///         return Err(ControlError::NotSupported);
///     };
///     Ok(match command {
///         Cover::Open => "up".to_owned(),
///         Cover::Close => "down".to_owned(),
///         Cover::Stop => "stop".to_owned(),
///         Cover::Position(position) => format!("to {}", position.get()),
///         // It has not said that it can be tilted.
///         Cover::OpenTilt | Cover::CloseTilt | Cover::StopTilt | Cover::TiltPosition(_) => {
///             return Err(ControlError::NotSupported);
///         }
///     })
/// }
/// ```
///
/// Hence `non_exhaustive`: a new kind of device is nothing that the adapter of
/// a lamp has to decide on. What one kind can be asked for is complete, though,
/// and is matched without a wildcard. Whoever adds covers finds out from the
/// compiler that one of their commands has been forgotten.
///
/// There is no toggle: the home decides by the state it knows, as Home
/// Assistant does (`ToggleEntity.async_toggle`, `helpers/entity.py`).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Command {
    /// Switch a light or a switch on.
    TurnOn(TurnOn),
    /// Switch a light or a switch off.
    TurnOff(TurnOff),
    /// Move a cover, or stop it.
    Cover(Cover),
}

impl Command {
    /// Switch it on, as the device likes. It is all that a switch is asked for
    /// when it goes on.
    pub const ON: Self = Self::TurnOn(TurnOn {
        brightness: None,
        color: None,
        effect: None,
        transition: None,
        flash: None,
    });

    /// Switch it off, as the device likes.
    pub const OFF: Self = Self::TurnOff(TurnOff {
        transition: None,
        flash: None,
    });
}

/// How something is to go on. What is `None` is as the device likes.
///
/// For a switch all of it is `None`. A light is asked for nothing that it has
/// not said it can do (`filter_turn_on_params`, `components/light/__init__.py`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TurnOn {
    /// How bright, from 1 to 255. On with no light at all is [`TurnOff`].
    pub brightness: Option<NonZeroU8>,
    pub color: Option<Color>,
    /// An effect of its own, by its name. It may be a name that is not in the
    /// list the light has reported.
    pub effect: Option<String>,
    /// How long it takes until it is as it shall be.
    pub transition: Option<Duration>,
    pub flash: Option<Flash>,
}

/// How something is to go off. What is `None` is as the device likes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnOff {
    /// How long it takes until it is dark.
    pub transition: Option<Duration>,
    pub flash: Option<Flash>,
}

/// The colour of a light.
///
/// It is always in one of the ways the light has reported in
/// `supported_color_modes`: the home converts what somebody asks for in another
/// one. [`crate::color`] has the arithmetic for the states a light reports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    /// `color_temp`: a white, in kelvin. What is warmer or colder than the
    /// light has said it can is for the light to round.
    Kelvin(u32),
    /// `hs`: the hue from 0 to 360 and the saturation from 0 to 100.
    Hs(f64, f64),
    /// `xy`: a point of the CIE 1931 colour space, both from 0 to 1.
    Xy(f64, f64),
    /// `rgb`: red, green and blue.
    Rgb(u8, u8, u8),
    /// `rgbw`: red, green, blue and white.
    Rgbw(u8, u8, u8, u8),
    /// `rgbww`: red, green, blue, cold white and warm white.
    Rgbww(u8, u8, u8, u8, u8),
    /// `white`: the white of a light that has a lamp for it besides the
    /// coloured ones. How bright it is, is for `brightness` to say.
    White,
}

/// How long a light flashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flash {
    /// Once or twice, so that somebody looks up.
    Short,
    /// For a while.
    Long,
}

/// What a cover can be asked for: a blind, a curtain, a garage door.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cover {
    Open,
    Close,
    /// Stay where it is.
    Stop,
    /// How far open, 0 is closed.
    Position(Percent),
    OpenTilt,
    CloseTilt,
    StopTilt,
    /// How far open its slats, 0 is closed.
    TiltPosition(Percent),
}

/// A part of a whole, from 0 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Percent(u8);

impl Percent {
    /// `None` for more than 100.
    #[must_use]
    pub const fn new(value: u8) -> Option<Self> {
        if value <= 100 {
            Some(Self(value))
        } else {
            None
        }
    }

    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}
