// SPDX-License-Identifier: Apache-2.0
//! What the members of a group are asked for when the group is asked for
//! something.
//!
//! Each of them is asked with the service of its kind, as if somebody had named
//! it, so that every lamp gets the colour in the way it knows. One that cannot do
//! it is left out.

use crate::combine::features_of;
use cave_home_hub::State;
use cave_home_hub::command::{
    Color, Command, Cover, Direction, Fan, Flash, MediaPlayer, TurnOff, TurnOn, Valve, When,
};
use cave_home_hub::feature::{cover, fan, media_player as player, valve};
use serde_json::{Map, Value, json};

/// A service, what it is told, and what an entity has to be able to do for it:
/// any of these, or nothing special.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub service: &'static str,
    pub data: Map<String, Value>,
    pub needs: u32,
}

impl Call {
    fn new(service: &'static str, needs: u32) -> Self {
        Self {
            service,
            data: Map::new(),
            needs,
        }
    }

    fn with(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.data.insert(name.to_owned(), value.into());
        self
    }

    fn with_some(self, name: &str, value: Option<impl Into<Value>>) -> Self {
        match value {
            Some(value) => self.with(name, value),
            None => self,
        }
    }

    /// Whether `member` can be asked for it.
    pub fn is_for(&self, member: &State) -> bool {
        self.needs == 0 || features_of(member) & u64::from(self.needs) != 0
    }
}

/// What to call for `command`, `None` if there is no such thing for a group.
pub fn call(command: Command) -> Option<Call> {
    Some(match command {
        Command::TurnOn(wanted) => turn_on(wanted),
        Command::TurnOff(TurnOff { transition, flash }) => Call::new("turn_off", 0)
            .with_some("transition", transition.map(|time| time.as_secs_f64()))
            .with_some("flash", flash.map(word)),
        Command::Cover(command) => cover(command),
        // Whoever does not know the speed moves as it likes.
        Command::CoverAtSpeed(command, speed) => cover(command).with("speed", speed),
        Command::Valve(command) => match command {
            Valve::Open => Call::new("open_valve", valve::OPEN),
            Valve::Close => Call::new("close_valve", valve::CLOSE),
            Valve::Stop => Call::new("stop_valve", valve::STOP),
            // The home opens and closes one that knows positions like this, and
            // some of the members may know none.
            Valve::Position(position) if position.get() == 100 => {
                Call::new("open_valve", valve::OPEN)
            }
            Valve::Position(position) if position.get() == 0 => {
                Call::new("close_valve", valve::CLOSE)
            }
            Valve::Position(position) => Call::new("set_valve_position", valve::SET_POSITION)
                .with("position", position.get()),
        },
        Command::Fan(command) => blow(&command)?,
        Command::Press => Call::new("press", 0),
        Command::MediaPlayer(command) => play(command)?,
        _ => return None,
    })
}

const fn word(flash: Flash) -> &'static str {
    match flash {
        Flash::Short => "short",
        Flash::Long => "long",
    }
}

fn turn_on(wanted: TurnOn) -> Call {
    let brightness = wanted.brightness.map(std::num::NonZeroU8::get);
    let mut call = Call::new("turn_on", 0)
        .with_some("effect", wanted.effect)
        .with_some(
            "transition",
            wanted.transition.map(|time| time.as_secs_f64()),
        )
        .with_some("flash", wanted.flash.map(word));
    let color = match wanted.color {
        // It says how bright as well.
        Some(Color::White) => {
            return call.with("white", brightness.map_or_else(|| json!(true), Value::from));
        }
        Some(Color::Kelvin(kelvin)) => Some(("color_temp_kelvin", json!(kelvin))),
        Some(Color::Hs(hue, saturation)) => Some(("hs_color", json!([hue, saturation]))),
        Some(Color::Xy(x, y)) => Some(("xy_color", json!([x, y]))),
        Some(Color::Rgb(red, green, blue)) => Some(("rgb_color", json!([red, green, blue]))),
        Some(Color::Rgbw(red, green, blue, white)) => {
            Some(("rgbw_color", json!([red, green, blue, white])))
        }
        Some(Color::Rgbww(red, green, blue, cold, warm)) => {
            Some(("rgbww_color", json!([red, green, blue, cold, warm])))
        }
        None => None,
    };
    if let Some((name, color)) = color {
        call = call.with(name, color);
    }
    call.with_some("brightness", brightness)
}

fn cover(command: Cover) -> Call {
    match command {
        Cover::Open => Call::new("open_cover", cover::OPEN),
        Cover::Close => Call::new("close_cover", cover::CLOSE),
        Cover::Stop => Call::new("stop_cover", cover::STOP),
        Cover::Position(position) => {
            Call::new("set_cover_position", cover::SET_POSITION).with("position", position.get())
        }
        Cover::OpenTilt => Call::new("open_cover_tilt", cover::OPEN_TILT),
        Cover::CloseTilt => Call::new("close_cover_tilt", cover::CLOSE_TILT),
        Cover::StopTilt => Call::new("stop_cover_tilt", cover::STOP_TILT),
        Cover::TiltPosition(position) => {
            Call::new("set_cover_tilt_position", cover::SET_TILT_POSITION)
                .with("tilt_position", position.get())
        }
    }
}

fn blow(command: &Fan) -> Option<Call> {
    Some(match command {
        // With a speed only those are meant that know one.
        Fan::On {
            speed: Some(speed), ..
        }
        | Fan::Speed(speed) => {
            Call::new("set_percentage", fan::SET_SPEED).with("percentage", speed.get())
        }
        Fan::On { speed: None, .. } => Call::new("turn_on", fan::TURN_ON),
        Fan::Off => Call::new("turn_off", fan::TURN_OFF),
        Fan::Oscillate(is) => Call::new("oscillate", fan::OSCILLATE).with("oscillating", *is),
        Fan::Direction(direction) => {
            let word = match direction {
                Direction::Forward => "forward",
                Direction::Reverse => "reverse",
            };
            Call::new("set_direction", fan::DIRECTION).with("direction", word)
        }
        // A group says that it has none.
        Fan::Preset(_) => return None,
    })
}

fn play(command: MediaPlayer) -> Option<Call> {
    let tracks = player::NEXT_TRACK;
    Some(match command {
        MediaPlayer::On => Call::new("turn_on", player::TURN_ON),
        MediaPlayer::Off => Call::new("turn_off", player::TURN_OFF),
        MediaPlayer::Play => Call::new("media_play", player::PLAY),
        MediaPlayer::Pause => Call::new("media_pause", player::PAUSE),
        MediaPlayer::Stop => Call::new("media_stop", player::STOP),
        MediaPlayer::Next => Call::new("media_next_track", tracks),
        MediaPlayer::Previous => Call::new("media_previous_track", player::PREVIOUS_TRACK),
        MediaPlayer::Volume(level) => {
            Call::new("volume_set", player::VOLUME_SET).with("volume_level", level)
        }
        // Each by its own step, from where it is.
        MediaPlayer::VolumeUp => Call::new("volume_up", player::VOLUME_SET | player::VOLUME_STEP),
        MediaPlayer::VolumeDown => {
            Call::new("volume_down", player::VOLUME_SET | player::VOLUME_STEP)
        }
        MediaPlayer::Mute(is) => {
            Call::new("volume_mute", player::VOLUME_MUTE).with("is_volume_muted", is)
        }
        MediaPlayer::Seek(place) => {
            Call::new("media_seek", player::SEEK).with("seek_position", place.as_secs_f64())
        }
        MediaPlayer::Shuffle(is) => {
            Call::new("shuffle_set", player::SHUFFLE_SET).with("shuffle", is)
        }
        MediaPlayer::ClearPlaylist => Call::new("clear_playlist", player::CLEAR_PLAYLIST),
        MediaPlayer::PlayMedia(media) => Call::new("play_media", player::PLAY_MEDIA)
            .with("media_content_id", media.id)
            .with("media_content_type", media.kind)
            .with_some("enqueue", when(media.when))
            .with_some("announce", (media.when == When::InBetween).then_some(true)),
        // A group says that it can do none of these.
        MediaPlayer::Source(_)
        | MediaPlayer::SoundMode(_)
        | MediaPlayer::Repeat(_)
        | MediaPlayer::Join(_)
        | MediaPlayer::Unjoin => return None,
    })
}

const fn when(when: When) -> Option<&'static str> {
    match when {
        When::AsItLikes | When::InBetween => None,
        When::Now => Some("play"),
        When::Instead => Some("replace"),
        When::Next => Some("next"),
        When::Last => Some("add"),
    }
}
