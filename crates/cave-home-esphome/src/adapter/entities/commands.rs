// SPDX-License-Identifier: Apache-2.0
//! What valves, texts, dates and times, updates, water heaters, alarms and
//! media players are told: the modules of these names in `components/esphome`.

use super::Message;
use super::degrees::from_celsius;
use super::numbers::meant;
use super::shown::HEATS;
use crate::messages::{
    AlarmControlPanelCommandRequest, DateCommandRequest, DateTimeCommandRequest,
    ListEntitiesAlarmControlPanelResponse, ListEntitiesDateResponse, ListEntitiesDateTimeResponse,
    ListEntitiesMediaPlayerResponse, ListEntitiesTextResponse, ListEntitiesTimeResponse,
    ListEntitiesUpdateResponse, ListEntitiesValveResponse, ListEntitiesWaterHeaterResponse,
    MediaPlayerCommandRequest, Numbered, TextCommandRequest, TimeCommandRequest,
    UpdateCommandRequest, ValveCommandRequest, WaterHeaterCommandRequest,
};
use cave_home_hub::ControlError;
use cave_home_hub::command::{
    Alarm, Code, Date, MediaPlayer, OffsetDateTime, Repeat, Time, Valve, WaterHeater, When,
};

pub fn valve(listed: &ListEntitiesValveResponse, command: Valve) -> Message {
    let position = match command {
        Valve::Open => Some(1.0),
        Valve::Close => Some(0.0),
        Valve::Stop => None,
        Valve::Position(percent) => Some((f64::from(percent.get()) / 100.0) as f32),
    };
    let command = ValveCommandRequest {
        key: listed.key,
        has_position: position.is_some(),
        position: position.unwrap_or_default(),
        stop: command == Valve::Stop,
        device_id: listed.device_id,
    };
    command.body()
}

pub fn text(listed: &ListEntitiesTextResponse, text: &str) -> Message {
    let command = TextCommandRequest {
        key: listed.key,
        state: text.to_owned(),
        device_id: listed.device_id,
    };
    command.body()
}

/// # Errors
/// It is a day before the year 0.
pub fn date(listed: &ListEntitiesDateResponse, date: Date) -> Result<Message, ControlError> {
    let command = DateCommandRequest {
        key: listed.key,
        year: u32::try_from(date.year()).map_err(|_| impossible())?,
        month: u8::from(date.month()).into(),
        day: date.day().into(),
        device_id: listed.device_id,
    };
    Ok(command.body())
}

pub fn time(listed: &ListEntitiesTimeResponse, time: Time) -> Message {
    let command = TimeCommandRequest {
        key: listed.key,
        hour: time.hour().into(),
        minute: time.minute().into(),
        second: time.second().into(),
        device_id: listed.device_id,
    };
    command.body()
}

/// # Errors
/// The device counts the seconds from 1970 to 2106.
pub fn date_time(
    listed: &ListEntitiesDateTimeResponse,
    moment: OffsetDateTime,
) -> Result<Message, ControlError> {
    let command = DateTimeCommandRequest {
        key: listed.key,
        epoch_seconds: u32::try_from(moment.unix_timestamp()).map_err(|_| impossible())?,
        device_id: listed.device_id,
    };
    Ok(command.body())
}

fn impossible() -> ControlError {
    ControlError::Unsuitable("the device cannot count to that date".to_owned())
}

/// Install the version that the device has said is the latest one.
pub fn install(listed: &ListEntitiesUpdateResponse) -> Message {
    let command = UpdateCommandRequest {
        key: listed.key,
        command: 1,
        device_id: listed.device_id,
    };
    command.body()
}

/// # Errors
/// The device does not have the mode.
pub fn water_heater(
    listed: &ListEntitiesWaterHeaterResponse,
    command: &WaterHeater,
) -> Result<Message, ControlError> {
    /// `WaterHeaterCommandField` and `WaterHeaterStateFlag`
    const MODE: u32 = 1;
    const TEMPERATURE: u32 = 1 << 1;
    const ON: u32 = 1 << 5;
    const AWAY: u32 = 1 << 6;
    const IS_AWAY: u32 = 1;
    const IS_ON: u32 = 1 << 1;
    let flag = |has_fields, state| WaterHeaterCommandRequest {
        has_fields,
        state,
        ..WaterHeaterCommandRequest::default()
    };
    let to_mode = |name: &str| {
        let mut modes = listed.supported_modes.iter().copied();
        let mode = modes.find(|mode| {
            let known = usize::try_from(*mode).ok().and_then(|mode| HEATS.get(mode));
            known == Some(&name)
        });
        let mode = mode.ok_or_else(|| {
            let why = format!("the device has no `operation_mode` with the name `{name}`");
            ControlError::Unsuitable(why)
        })?;
        Ok(WaterHeaterCommandRequest {
            has_fields: MODE,
            mode,
            ..WaterHeaterCommandRequest::default()
        })
    };
    let command = match command {
        WaterHeater::On => flag(ON, IS_ON),
        WaterHeater::Off => flag(ON, 0),
        WaterHeater::Away(true) => flag(AWAY, IS_AWAY),
        WaterHeater::Away(false) => flag(AWAY, 0),
        WaterHeater::Mode(name) => to_mode(name)?,
        // Home Assistant drops the mode here. It is asked for, so it is told.
        WaterHeater::Temperature { to, mode } => {
            let command = mode
                .as_deref()
                .map(to_mode)
                .transpose()?
                .unwrap_or_default();
            WaterHeaterCommandRequest {
                has_fields: command.has_fields | TEMPERATURE,
                target_temperature: from_celsius(
                    listed.temperature_unit,
                    *to,
                    meant(listed.min_temperature),
                    meant(listed.max_temperature),
                ) as f32,
                ..command
            }
        }
    };
    let command = WaterHeaterCommandRequest {
        key: listed.key,
        device_id: listed.device_id,
        ..command
    };
    Ok(command.body())
}

pub fn alarm(
    listed: &ListEntitiesAlarmControlPanelResponse,
    command: Alarm,
    code: Option<&Code>,
) -> Message {
    let command = AlarmControlPanelCommandRequest {
        key: listed.key,
        command: match command {
            Alarm::Disarm => 0,
            Alarm::ArmAway => 1,
            Alarm::ArmHome => 2,
            Alarm::ArmNight => 3,
            Alarm::ArmVacation => 4,
            Alarm::ArmCustom => 5,
            Alarm::Trigger => 6,
        },
        code: code.map_or_else(String::new, |code| code.as_str().to_owned()),
        device_id: listed.device_id,
    };
    command.body()
}

/// # Errors
/// There is no such command in this protocol.
pub fn media_player(
    listed: &ListEntitiesMediaPlayerResponse,
    command: &MediaPlayer,
) -> Result<Message, ControlError> {
    let press = |command| MediaPlayerCommandRequest {
        has_command: true,
        command,
        ..MediaPlayerCommandRequest::default()
    };
    let command = match command {
        MediaPlayer::Play => press(0),
        MediaPlayer::Pause => press(1),
        MediaPlayer::Stop => press(2),
        MediaPlayer::Mute(true) => press(3),
        MediaPlayer::Mute(false) => press(4),
        MediaPlayer::VolumeUp => press(6),
        MediaPlayer::VolumeDown => press(7),
        MediaPlayer::Repeat(Repeat::One) => press(9),
        MediaPlayer::Repeat(Repeat::Off) => press(10),
        MediaPlayer::ClearPlaylist => press(11),
        MediaPlayer::On => press(12),
        MediaPlayer::Off => press(13),
        MediaPlayer::Volume(volume) => MediaPlayerCommandRequest {
            has_volume: true,
            volume: *volume as f32,
            ..MediaPlayerCommandRequest::default()
        },
        // It would play now, and somebody wants to hear the rest first.
        MediaPlayer::PlayMedia(media) if matches!(media.when, When::Next | When::Last) => {
            let why = "the device plays at once, and has no list of what comes next";
            return Err(ControlError::Unsuitable(why.to_owned()));
        }
        MediaPlayer::PlayMedia(media) => MediaPlayerCommandRequest {
            has_media_url: true,
            media_url: media.id.clone(),
            has_announcement: media.when == When::InBetween,
            announcement: media.when == When::InBetween,
            ..MediaPlayerCommandRequest::default()
        },
        MediaPlayer::Next
        | MediaPlayer::Previous
        | MediaPlayer::Seek(_)
        | MediaPlayer::Source(_)
        | MediaPlayer::SoundMode(_)
        | MediaPlayer::Shuffle(_)
        | MediaPlayer::Repeat(Repeat::All)
        | MediaPlayer::Join(_)
        | MediaPlayer::Unjoin => return Err(ControlError::NotSupported),
    };
    let command = MediaPlayerCommandRequest {
        key: listed.key,
        device_id: listed.device_id,
        ..command
    };
    Ok(command.body())
}
