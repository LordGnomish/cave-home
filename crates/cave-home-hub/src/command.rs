// SPDX-License-Identifier: Apache-2.0
//! What a device can be asked for, by the kind of device.
//!
//! The kinds and what there is to ask of them are those of Home Assistant
//! (`components/<domain>/services.py`). An adapter gets them
//! through its [`Control`](crate::Control), checked and in the form its device
//! has said it knows: see [`crate::feature`] for how it says that.

use crate::services::pattern::is_like;
use std::fmt;
use std::num::NonZeroU8;
use std::time::Duration;

// What some of the commands are made of, so that an adapter needs no other crate.
pub use time::{Date, OffsetDateTime, Time};

/// What the home asks of a device.
///
/// An entity is only asked for what its domain has: a light and a switch for
/// [`TurnOn`] and [`TurnOff`], a cover for [`Cover`], and so on. So an adapter
/// matches the kinds it adds and answers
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
///
/// Where it is printed a [`Text`](Self::Text) does not show what it says, which
/// may be a password.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum Command {
    /// Switch a light or a switch on.
    TurnOn(TurnOn),
    /// Switch a light or a switch off.
    TurnOff(TurnOff),
    /// Move a cover, or stop it.
    Cover(Cover),
    /// Open or close a cover or move it to a position, at one of the
    /// `supported_speeds` it has reported. One that has none is never asked for
    /// this.
    CoverAtSpeed(Cover, String),
    /// Set a heater, a thermostat or an air conditioner.
    Climate(Climate),
    /// Lock or unlock, with the code somebody has typed.
    Lock(Lock, Option<Code>),
    /// Switch a fan, or say how it is to blow.
    Fan(Fan),
    /// Press a button.
    Press,
    /// Choose this option of a selection, one of the `options` it has reported.
    Select(String),
    /// Set a number, within the `min` and `max` it has reported, or 0 and 100.
    Number(f64),
    /// Activate a scene that a device has, in this time.
    Activate(Option<Duration>),
    /// Turn a valve, for water or for gas.
    Valve(Valve),
    /// Set a text.
    Text(String),
    /// Sound a siren, or silence it.
    Siren(Siren),
    /// Send a robot off to clean, or call it back.
    Vacuum(Vacuum),
    /// Send a robot off to mow, or call it back.
    LawnMower(LawnMower),
    /// Play music or a film, or say how.
    MediaPlayer(MediaPlayer),
    /// Set a humidifier or a dehumidifier.
    Humidifier(Humidifier),
    /// Set what heats the water.
    WaterHeater(WaterHeater),
    /// Arm an alarm or disarm it, with the code somebody has typed.
    Alarm(Alarm, Option<Code>),
    /// Set a date.
    Date(Date),
    /// Set a time of day.
    Time(Time),
    /// Set a date and a time: this moment, as the clock of the home shows it.
    DateTime(OffsetDateTime),
    /// Install a new version of its software.
    Install(Install),
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, says): (&str, &dyn fmt::Debug) = match self {
            Self::Press => return f.write_str("Press"),
            Self::Text(_) => return f.write_str("Text(..)"),
            Self::CoverAtSpeed(cover, speed) => {
                return f
                    .debug_tuple("CoverAtSpeed")
                    .field(cover)
                    .field(speed)
                    .finish();
            }
            Self::Lock(lock, code) => return with_code(f, "Lock", lock, code.as_ref()),
            Self::Alarm(alarm, code) => return with_code(f, "Alarm", alarm, code.as_ref()),
            Self::TurnOn(on) => ("TurnOn", on),
            Self::TurnOff(off) => ("TurnOff", off),
            Self::Cover(cover) => ("Cover", cover),
            Self::Climate(climate) => ("Climate", climate),
            Self::Fan(fan) => ("Fan", fan),
            Self::Select(option) => ("Select", option),
            Self::Number(number) => ("Number", number),
            Self::Activate(time) => ("Activate", time),
            Self::Valve(valve) => ("Valve", valve),
            Self::Siren(siren) => ("Siren", siren),
            Self::Vacuum(vacuum) => ("Vacuum", vacuum),
            Self::LawnMower(mower) => ("LawnMower", mower),
            Self::MediaPlayer(player) => ("MediaPlayer", player),
            Self::Humidifier(humidifier) => ("Humidifier", humidifier),
            Self::WaterHeater(heater) => ("WaterHeater", heater),
            Self::Date(date) => ("Date", date),
            Self::Time(time) => ("Time", time),
            Self::DateTime(moment) => ("DateTime", moment),
            Self::Install(install) => ("Install", install),
        };
        f.debug_tuple(name).field(says).finish()
    }
}

fn with_code(
    f: &mut fmt::Formatter<'_>,
    name: &str,
    what: &dyn fmt::Debug,
    code: Option<&Code>,
) -> fmt::Result {
    f.debug_tuple(name).field(what).field(&code).finish()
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
/// not said it can do (`filter_turn_on_params`, `components/light/helper.py`).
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
    ///
    /// A colour temperature is made of the two whites alone, and together they
    /// are as bright as the light is to be: `brightness` is in them already. Any
    /// other colour is at full brightness, and `brightness` says the rest. Home
    /// Assistant has these two ways as well.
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

/// What a heater, a thermostat or an air conditioner can be asked for
/// (`climate`). Temperatures are in °C.
#[derive(Debug, Clone, PartialEq)]
pub enum Climate {
    /// Go on. A device without a command for that takes up this mode, which is
    /// `None` if it has none that Home Assistant would choose.
    On(Option<HvacMode>),
    /// Go off. For a device without a command for that it is
    /// [`HvacMode::Off`]. A toggle can ask for it although the device has only
    /// said that it can go on.
    Off,
    /// One of the `hvac_modes` it has reported.
    Mode(HvacMode),
    /// Within the `min_temp` and `max_temp` it has reported, or 7 and 35.
    Temperature {
        to: Temperature,
        /// Take up this mode as well. It may be one that it has not reported.
        mode: Option<HvacMode>,
    },
    /// Within the `min_humidity` and `max_humidity` it has reported, or 30 and
    /// 99.
    Humidity(Percent),
    /// One of the `preset_modes` it has reported.
    Preset(String),
    /// One of the `fan_modes` it has reported.
    FanMode(String),
    /// One of the `swing_modes` it has reported.
    SwingMode(String),
    /// One of the `swing_horizontal_modes` it has reported.
    SwingHorizontalMode(String),
}

/// How warm it is to be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Temperature {
    To(f64),
    /// Heat below the first one, cool above the second one. The first one is
    /// not the higher one.
    Between(f64, f64),
}

/// What a heater or an air conditioner does (`HVACMode`,
/// `components/climate/const.py`). It is its state as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HvacMode {
    Off,
    Heat,
    Cool,
    /// Heat or cool, whatever is needed to stay between two temperatures.
    HeatCool,
    /// As the device thinks best.
    Auto,
    Dry,
    FanOnly,
}

impl HvacMode {
    /// All of them.
    pub const ALL: [Self; 7] = [
        Self::Off,
        Self::Heat,
        Self::Cool,
        Self::HeatCool,
        Self::Auto,
        Self::Dry,
        Self::FanOnly,
    ];

    /// The word for it in a state, in `hvac_modes` and in a call.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Heat => "heat",
            Self::Cool => "cool",
            Self::HeatCool => "heat_cool",
            Self::Auto => "auto",
            Self::Dry => "dry",
            Self::FanOnly => "fan_only",
        }
    }

    /// The one with this word.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.word() == word)
    }
}

/// What a lock can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    Lock,
    Unlock,
    /// Open the door too, by pulling the latch.
    Open,
}

/// What a person types so that a lock or an alarm obeys. The home has compared it
/// with the `code_format` of the lock and nothing else: whether it is the right
/// one, only the device knows.
///
/// It does not show up where a [`Command`] is printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Code(String);

impl Code {
    /// What a service says when the code does not suit the lock, or when there is
    /// none.
    pub const UNSUITABLE: &'static str = "the device needs a `code` that suits it";

    /// What a service says about a lock whose `code_format` nobody can read. No
    /// code opens it then.
    pub const UNREADABLE_FORMAT: &'static str = "the `code_format` of the device cannot be read, \
        so nobody can tell whether the code fits";

    #[must_use]
    pub const fn new(code: String) -> Self {
        Self(code)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether a lock with this `code_format` takes `code`, `None` if nobody can
    /// read that. One that takes an empty code can be asked without any.
    #[must_use]
    pub fn suits(code_format: &str, code: &str) -> Option<bool> {
        is_like(code_format, code)
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Code(..)")
    }
}

/// What a valve can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Valve {
    /// Only for one that knows no positions.
    Open,
    /// Only for one that knows no positions.
    Close,
    /// Stay where it is.
    Stop,
    /// How far open, 0 is closed. One that has said that it knows positions is
    /// opened and closed with this as well.
    Position(Percent),
}

/// What a fan can be asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fan {
    /// Go on, with this speed or in this mode, or as the fan likes.
    On {
        /// Never 0. On without any speed is [`Off`](Self::Off).
        speed: Option<Percent>,
        /// One of the `preset_modes` it has reported.
        preset: Option<String>,
    },
    /// Go off. This can come to a fan that has not said that it can: for a speed
    /// of 0, for slower at the lowest speed, and for a toggle.
    Off,
    /// Never 0, which is [`Off`](Self::Off).
    Speed(Percent),
    /// One of the `preset_modes` it has reported.
    Preset(String),
    /// Turn from side to side, or stop that.
    Oscillate(bool),
    Direction(Direction),
}

/// Which way a fan turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// In summer: it blows at whoever sits below.
    Forward,
    /// In winter: it brings the warm air down along the walls.
    Reverse,
}

/// What a siren can be asked for.
#[derive(Debug, Clone, PartialEq)]
pub enum Siren {
    On {
        /// One of the `available_tones` it has reported. Where those have a
        /// number and a name each, it is the number.
        tone: Option<String>,
        duration: Option<Duration>,
        /// How loud, from 0 to 1.
        volume: Option<f64>,
    },
    Off,
}

/// What a robot that cleans the floor can be asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vacuum {
    Start,
    /// Stay where it is, and go on later.
    Pause,
    Stop,
    ReturnToBase,
    /// Clean here.
    CleanSpot,
    /// Make a noise, so that somebody finds it.
    Locate,
    /// How hard it sucks. It may be a word that is not in the `fan_speed_list`
    /// it has reported.
    FanSpeed(String),
}

/// What a robot that mows the lawn can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LawnMower {
    /// Mow, or go on with it.
    Start,
    /// Stay where it is, and go on later.
    Pause,
    /// Go home.
    Dock,
    /// Stay where it is, and give up mowing.
    Stop,
}

/// What a television, a radio or a loudspeaker can be asked for.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaPlayer {
    On,
    Off,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    /// How loud, from 0 to 1.
    Volume(f64),
    /// Only for one that has said that it can do that by itself
    /// ([`VOLUME_STEP`](crate::feature::media_player::VOLUME_STEP)).
    VolumeUp,
    VolumeDown,
    Mute(bool),
    /// Go to this place in what it plays.
    Seek(Duration),
    /// It may be a word that is not in the `source_list` it has reported.
    Source(String),
    /// It may be a word that is not in the `sound_mode_list` it has reported.
    SoundMode(String),
    Shuffle(bool),
    Repeat(Repeat),
    ClearPlaylist,
    /// Play together with these, by their entity ids.
    Join(Vec<String>),
    /// Play alone again.
    Unjoin,
    PlayMedia(Media),
}

/// What a player plays again when it has come to the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    Off,
    /// Everything in its list.
    All,
    /// The same piece.
    One,
}

/// Something to play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    /// An address, or whatever tells it from others where it comes from
    /// (`media_content_id`).
    pub id: String,
    /// `music` or `audio/mpeg` say (`media_content_type`).
    pub kind: String,
    pub when: When,
}

/// When something is to be played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// As the player likes, which is mostly now.
    AsItLikes,
    /// Now, and what is in the list after it.
    Now,
    /// Now, and nothing else after it.
    Instead,
    /// After what is playing at the moment.
    Next,
    /// After everything in the list.
    Last,
    /// Now, in between, and then what was playing goes on: for a voice that has
    /// something to say.
    InBetween,
}

/// What a humidifier or a dehumidifier can be asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Humidifier {
    On,
    Off,
    /// Within the `min_humidity` and `max_humidity` it has reported.
    Humidity(Percent),
    /// It may be a word that is not in the `available_modes` it has reported.
    Mode(String),
}

/// What a water heater can be asked for. Temperatures are in °C.
#[derive(Debug, Clone, PartialEq)]
pub enum WaterHeater {
    On,
    Off,
    /// Within the `min_temp` and `max_temp` it has reported, or 0 and 60.
    Temperature {
        to: f64,
        /// Take up this mode as well. It may be one that it has not reported.
        mode: Option<String>,
    },
    /// One of those in the `operation_list` it has reported.
    Mode(String),
    /// Save energy, because nobody is there.
    Away(bool),
}

/// What an alarm can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alarm {
    Disarm,
    /// Somebody is at home.
    ArmHome,
    /// Nobody is.
    ArmAway,
    ArmNight,
    ArmVacation,
    /// Without some of its sensors. Which ones, somebody has told the alarm
    /// itself.
    ArmCustom,
    /// Sound it.
    Trigger,
}

/// Which version of its software a device is to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// `None` for the latest one, which it has reported.
    pub version: Option<String>,
    /// Whether to save what is on the device first.
    pub backup: bool,
}
