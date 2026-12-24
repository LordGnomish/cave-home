// SPDX-License-Identifier: Apache-2.0
//! What an entity can do, as it says so itself.
//!
//! An adapter reports it with the state, in the attributes Home Assistant has
//! for it. The home refuses what a person asks of an entity
//! that cannot do it, so the adapter is asked for nothing else. One thing can
//! come all the same, as there: a fan is told to go off when somebody wants a
//! speed of 0, or slower at the lowest speed, and a toggle asks a fan or a
//! heater to go on or off if it has said one of the two. Whoever has a device
//! that is never to go off answers
//! [`NotSupported`](crate::ControlError::NotSupported) then.
//!
//! It belongs to every report, also to one of `unknown`: what a report leaves
//! out, the entity cannot do any more. While a device cannot be reached, and
//! after a restart, the home goes by what was said last.
//!
//! - `supported_features` is a number, the sum of the constants here:
//!   `json!(cover::OPEN | cover::CLOSE | cover::STOP)`.
//! - A light has `supported_color_modes` as well, a list of the words of
//!   [`Color`](crate::command::Color): `onoff` or `brightness` alone, or any of
//!   the others. With `color_temp` or `rgbww` it can also have
//!   `min_color_temp_kelvin` and `max_color_temp_kelvin` (2000 and 6535 if it
//!   does not say).
//! - A selection has `options`, and nothing can be chosen without them. A number
//!   has `min` and `max` (0 and 100 if it does not say).

use crate::Attributes;

/// What an entity of `domain` can do that has said `said`, and has no
/// `supported_features` in it: whoever goes by the features of others takes
/// this for one that does not say.
#[must_use]
pub fn usual(domain: &str, said: &Attributes) -> u32 {
    crate::services::features(domain, said)
}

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
///
/// Slats are closed at a tilt of 0 and open at 100. Those that turn from one side
/// to the other are closed at both ends and open in the middle, and those of some
/// blinds are the wrong way round: such a cover reports `open_tilt_position`,
/// from 0 to 100, and in `closed_tilt_positions` a list with 0, 100 or both, and
/// `toggle_cover_tilt` goes by them. `tilt_start_angle` and `tilt_end_angle`, in
/// degrees from -90 to 90, are only shown.
pub mod cover {
    pub const OPEN: u32 = 1;
    pub const CLOSE: u32 = 2;
    pub const SET_POSITION: u32 = 4;
    pub const STOP: u32 = 8;
    pub const OPEN_TILT: u32 = 16;
    pub const CLOSE_TILT: u32 = 32;
    pub const STOP_TILT: u32 = 64;
    pub const SET_TILT_POSITION: u32 = 128;
    /// Move at one of the speeds in `supported_speeds`, a list of words: those of
    /// Home Assistant are `fast`, `medium` and `slow`.
    pub const SPEED: u32 = 256;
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

/// A lock (`LockEntityFeature`, `components/lock/const.py`). Every lock can
/// be locked and unlocked.
///
/// One that wants a code says so with `code_format`, a regular expression of the
/// crate `regex`: one that only Python can read fits no code.
pub mod lock {
    /// Open the door as well.
    pub const OPEN: u32 = 1;
}

/// A valve (`ValveEntityFeature`, `components/valve/const.py`). It has none
/// of them if it does not say.
pub mod valve {
    pub const OPEN: u32 = 1;
    pub const CLOSE: u32 = 2;
    pub const SET_POSITION: u32 = 4;
    pub const STOP: u32 = 8;
}

/// A fan (`FanEntityFeature`, `components/fan/const.py`). It has none of them
/// if it does not say.
pub mod fan {
    /// A speed in percent, which it reports as `percentage`. A fan with few
    /// speeds says with `percentage_step` how far they are from one another: 25
    /// if it has four.
    ///
    /// The home counts them as `util/percentage.py` of Home Assistant does. The
    /// three speeds of a fan are 33, 66 and 100, rounded down, and that is what
    /// it reports: one that calls its second speed 67 is told 66 for slower, each
    /// time. A wish is rounded up to the next speed, so 34 to 66 is the second
    /// one.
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

/// A siren (`SirenEntityFeature`, `components/siren/const.py`). It has none of
/// them if it does not say.
pub mod siren {
    pub const TURN_ON: u32 = 1;
    pub const TURN_OFF: u32 = 2;
    /// The tones in `available_tones`.
    pub const TONES: u32 = 4;
    pub const VOLUME_SET: u32 = 8;
    pub const DURATION: u32 = 16;
}

/// A robot that cleans the floor (`VacuumEntityFeature`,
/// `components/vacuum/const.py`). It has none of them if it does not say.
pub mod vacuum {
    pub const PAUSE: u32 = 4;
    pub const STOP: u32 = 8;
    pub const RETURN_HOME: u32 = 16;
    /// The words in `fan_speed_list`.
    pub const FAN_SPEED: u32 = 32;
    pub const LOCATE: u32 = 512;
    pub const CLEAN_SPOT: u32 = 1024;
    pub const START: u32 = 8192;
}

/// A robot that mows the lawn (`LawnMowerEntityFeature`,
/// `components/lawn_mower/const.py`). It has none of them if it does not say.
pub mod lawn_mower {
    pub const START_MOWING: u32 = 1;
    pub const PAUSE: u32 = 2;
    pub const DOCK: u32 = 4;
    pub const STOP: u32 = 8;
}

/// A television, a radio, a loudspeaker (`MediaPlayerEntityFeature`,
/// `components/media_player/const.py`). It has none of them if it does not say.
pub mod media_player {
    pub const PAUSE: u32 = 1;
    pub const SEEK: u32 = 2;
    /// Any volume. One that can do this can be made louder and quieter as well,
    /// as long as it reports its `volume_level`.
    pub const VOLUME_SET: u32 = 4;
    pub const VOLUME_MUTE: u32 = 8;
    pub const PREVIOUS_TRACK: u32 = 16;
    pub const NEXT_TRACK: u32 = 32;
    pub const TURN_ON: u32 = 128;
    pub const TURN_OFF: u32 = 256;
    pub const PLAY_MEDIA: u32 = 512;
    /// Louder and quieter, by a step of its own.
    pub const VOLUME_STEP: u32 = 1024;
    /// The words in `source_list`.
    pub const SELECT_SOURCE: u32 = 2048;
    pub const STOP: u32 = 4096;
    pub const CLEAR_PLAYLIST: u32 = 8192;
    pub const PLAY: u32 = 16384;
    pub const SHUFFLE_SET: u32 = 32768;
    /// The words in `sound_mode_list`.
    pub const SELECT_SOUND_MODE: u32 = 65536;
    pub const REPEAT_SET: u32 = 262_144;
    /// Play together with others.
    pub const GROUPING: u32 = 524_288;
}

/// A humidifier (`HumidifierEntityFeature`, `components/humidifier/const.py`).
/// Every one can be switched, and told a humidity.
pub mod humidifier {
    /// The words in `available_modes`.
    pub const MODES: u32 = 1;
}

/// A water heater (`WaterHeaterEntityFeature`,
/// `components/water_heater/const.py`). It has none of them if it does not
/// say.
pub mod water_heater {
    /// A temperature in °C. Its limits are `min_temp` and `max_temp`, and 0 and
    /// 60 for a device that does not say: one that can be hotter has to say so.
    pub const TARGET_TEMPERATURE: u32 = 1;
    /// The words in `operation_list`.
    pub const OPERATION_MODE: u32 = 2;
    pub const AWAY_MODE: u32 = 4;
    pub const ON_OFF: u32 = 8;
}

/// An alarm (`AlarmControlPanelEntityFeature`,
/// `components/alarm_control_panel/const.py`). Every one can be disarmed. One
/// that is armed without a code says so with a `code_arm_required` of `false`.
pub mod alarm_control_panel {
    pub const ARM_HOME: u32 = 1;
    pub const ARM_AWAY: u32 = 2;
    pub const ARM_NIGHT: u32 = 4;
    pub const TRIGGER: u32 = 8;
    /// Without some of its sensors, for `alarm_arm_custom_bypass`.
    pub const ARM_CUSTOM: u32 = 16;
    pub const ARM_VACATION: u32 = 32;
}

/// The software of a device (`UpdateEntityFeature`,
/// `components/update/const.py`). It has none of them if it does not say.
///
/// It reports `installed_version` and `latest_version`, and `in_progress` while
/// it installs one.
pub mod update {
    pub const INSTALL: u32 = 1;
    /// Any version, and not only the latest one.
    pub const SPECIFIC_VERSION: u32 = 2;
    /// Save what is on the device first.
    pub const BACKUP: u32 = 8;
}
