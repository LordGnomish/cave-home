// SPDX-License-Identifier: Apache-2.0
//! What an entity can do, as it says so itself.
//!
//! An adapter reports it with the state, in the attributes Home Assistant has
//! for it, release 2026.5.2. The home asks an entity for nothing else, and
//! refuses what a person asks of an entity that cannot do it.
//!
//! - `supported_features` is a number, the sum of the constants here:
//!   `json!(cover::OPEN | cover::CLOSE | cover::STOP)`.
//! - A light has `supported_color_modes` as well, a list of the words of
//!   [`Color`](crate::command::Color): `onoff` or `brightness` alone, or any of
//!   the others. With `color_temp` or `rgbww` it can also have
//!   `min_color_temp_kelvin` and `max_color_temp_kelvin` (2000 and 6535 if it
//!   does not say).

/// A light (`LightEntityFeature`, `components/light/const.py`). It has none of
/// them if it does not say.
pub mod light {
    /// Effects, which it lists in `effect_list`.
    pub const EFFECT: u32 = 4;
    pub const FLASH: u32 = 8;
    pub const TRANSITION: u32 = 32;
}

/// A cover (`CoverEntityFeature`, `components/cover/const.py`).
///
/// One that does not say can be opened, closed and stopped. If it reports
/// `current_position` it can also be moved to a position, and with
/// `current_tilt_position` it can do all of that with its slats.
pub mod cover {
    pub const OPEN: u32 = 1;
    pub const CLOSE: u32 = 2;
    pub const SET_POSITION: u32 = 4;
    pub const STOP: u32 = 8;
    pub const OPEN_TILT: u32 = 16;
    pub const CLOSE_TILT: u32 = 32;
    pub const STOP_TILT: u32 = 64;
    pub const SET_TILT_POSITION: u32 = 128;
}

/// A heater, a thermostat or an air conditioner (`ClimateEntityFeature`,
/// `components/climate/const.py`). It has none of them if it does not say.
pub mod climate {
    /// One temperature. Its limits are `min_temp` and `max_temp`.
    pub const TARGET_TEMPERATURE: u32 = 1;
    /// Two temperatures to stay between.
    pub const TARGET_TEMPERATURE_RANGE: u32 = 2;
    /// A humidity. Its limits are `min_humidity` and `max_humidity`.
    pub const TARGET_HUMIDITY: u32 = 4;
    /// The modes in `fan_modes`.
    pub const FAN_MODE: u32 = 8;
    /// The modes in `preset_modes`.
    pub const PRESET_MODE: u32 = 16;
    /// The modes in `swing_modes`.
    pub const SWING_MODE: u32 = 32;
    pub const TURN_OFF: u32 = 128;
    pub const TURN_ON: u32 = 256;
    /// The modes in `swing_horizontal_modes`.
    pub const SWING_HORIZONTAL_MODE: u32 = 512;
}

/// A lock (`LockEntityFeature`, `components/lock/__init__.py`). Every lock can
/// be locked and unlocked. One that wants a code says so with `code_format`, a
/// regular expression.
pub mod lock {
    /// Open the door as well.
    pub const OPEN: u32 = 1;
}

/// A valve (`ValveEntityFeature`, `components/valve/__init__.py`). It has none
/// of them if it does not say.
pub mod valve {
    pub const OPEN: u32 = 1;
    pub const CLOSE: u32 = 2;
    pub const SET_POSITION: u32 = 4;
    pub const STOP: u32 = 8;
}

/// A fan (`FanEntityFeature`, `components/fan/__init__.py`). It has none of them
/// if it does not say.
pub mod fan {
    /// A speed in percent. A fan with few speeds says with `percentage_step`
    /// how far they are from one another: 25 if it has four.
    pub const SET_SPEED: u32 = 1;
    /// Turn from side to side.
    pub const OSCILLATE: u32 = 2;
    /// Turn the other way round.
    pub const DIRECTION: u32 = 4;
    /// The modes in `preset_modes`.
    pub const PRESET_MODE: u32 = 8;
    pub const TURN_OFF: u32 = 16;
    pub const TURN_ON: u32 = 32;
}
