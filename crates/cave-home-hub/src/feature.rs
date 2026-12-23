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
