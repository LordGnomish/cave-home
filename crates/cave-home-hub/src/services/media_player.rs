// SPDX-License-Identifier: Apache-2.0
//! `media_player`: televisions, radios and loudspeakers
//! (`components/media_player/__init__.py`).
//!
//! | service | takes |
//! |---|---|
//! | `turn_on`, `turn_off`, `toggle` | |
//! | `media_play`, `media_pause`, `media_play_pause`, `media_stop`, `media_next_track`, `media_previous_track` | |
//! | `volume_up`, `volume_down` | |
//! | `volume_set` | `volume_level` from 0 to 1 |
//! | `volume_mute` | `is_volume_muted` |
//! | `media_seek` | `seek_position` in seconds |
//! | `select_source`, `select_sound_mode` | `source`, `sound_mode` |
//! | `shuffle_set`, `repeat_set` | `shuffle`; `repeat`: `off`, `all` or `one` |
//! | `clear_playlist` | |
//! | `join`, `unjoin` | `group_members`: entity ids |
//! | `play_media` | `media_content_id` and `media_content_type`, or both in `media`; `enqueue` or `announce` |
//!
//! Home Assistant has `extra` for `play_media` as well, which is for the program
//! of one maker, and services that answer with lists of media.

use super::target::entity_ids;
use super::{Choose, Kind, Service, always, plain};
use crate::command::{Media, MediaPlayer, Repeat, When};
use crate::feature::media_player::{
    CLEAR_PLAYLIST, GROUPING, NEXT_TRACK, PAUSE, PLAY, PLAY_MEDIA, PREVIOUS_TRACK, REPEAT_SET,
    SEEK, SELECT_SOUND_MODE, SELECT_SOURCE, SHUFFLE_SET, STOP, TURN_OFF, TURN_ON, VOLUME_MUTE,
    VOLUME_SET, VOLUME_STEP,
};
use crate::service::{Entity, Fields};
use crate::{Command, ControlError};
use std::time::Duration;

const ID: &str = "media_content_id";
const KIND: &str = "media_content_type";

pub const MEDIA_PLAYER: Kind = Kind {
    domain: "media_player",
    features: |_| 0,
    services: &[
        plain("turn_on", &[TURN_ON], |_| Ok(player(MediaPlayer::On))),
        plain("turn_off", &[TURN_OFF], |_| Ok(player(MediaPlayer::Off))),
        plain("toggle", &[TURN_ON | TURN_OFF], |_| {
            Ok(Box::new(|device| {
                let is_off = device.is("off") || device.is("standby");
                let command = if is_off {
                    MediaPlayer::On
                } else {
                    MediaPlayer::Off
                };
                Ok(Command::MediaPlayer(command))
            }))
        }),
        plain("media_play", &[PLAY], |_| Ok(player(MediaPlayer::Play))),
        plain("media_pause", &[PAUSE], |_| Ok(player(MediaPlayer::Pause))),
        plain("media_play_pause", &[PLAY | PAUSE], |_| {
            Ok(Box::new(|device| {
                let plays = device.is("playing");
                let command = if plays {
                    MediaPlayer::Pause
                } else {
                    MediaPlayer::Play
                };
                Ok(Command::MediaPlayer(command))
            }))
        }),
        plain("media_stop", &[STOP], |_| Ok(player(MediaPlayer::Stop))),
        plain("media_next_track", &[NEXT_TRACK], |_| {
            Ok(player(MediaPlayer::Next))
        }),
        plain("media_previous_track", &[PREVIOUS_TRACK], |_| {
            Ok(player(MediaPlayer::Previous))
        }),
        plain("clear_playlist", &[CLEAR_PLAYLIST], |_| {
            Ok(player(MediaPlayer::ClearPlaylist))
        }),
        plain("volume_up", &[VOLUME_SET, VOLUME_STEP], |_| {
            Ok(Box::new(|device| {
                by_a_step(device, MediaPlayer::VolumeUp, 0.1)
            }))
        }),
        plain("volume_down", &[VOLUME_SET, VOLUME_STEP], |_| {
            Ok(Box::new(|device| {
                by_a_step(device, MediaPlayer::VolumeDown, -0.1)
            }))
        }),
        Service {
            name: "volume_set",
            takes: &[&["volume_level"]],
            needs: &[VOLUME_SET],
            read: |fields| {
                let level = fields.need("volume_level")?.number_in(0.0..=1.0)?;
                Ok(player(MediaPlayer::Volume(level)))
            },
        },
        Service {
            name: "volume_mute",
            takes: &[&["is_volume_muted"]],
            needs: &[VOLUME_MUTE],
            read: |fields| {
                let is_muted = fields.need("is_volume_muted")?.yes_or_no()?;
                Ok(player(MediaPlayer::Mute(is_muted)))
            },
        },
        Service {
            name: "media_seek",
            takes: &[&["seek_position"]],
            needs: &[SEEK],
            read: |fields| {
                let field = fields.need("seek_position")?;
                let place = Duration::try_from_secs_f64(field.number()?);
                let place = place.map_err(|_| field.takes("0 or more"))?;
                Ok(player(MediaPlayer::Seek(place)))
            },
        },
        Service {
            name: "select_source",
            takes: &[&["source"]],
            needs: &[SELECT_SOURCE],
            read: |fields| {
                let source = fields.need("source")?.text()?;
                Ok(player(MediaPlayer::Source(source)))
            },
        },
        Service {
            name: "select_sound_mode",
            takes: &[&["sound_mode"]],
            needs: &[SELECT_SOUND_MODE],
            read: |fields| {
                let mode = fields.need("sound_mode")?.text()?;
                Ok(player(MediaPlayer::SoundMode(mode)))
            },
        },
        Service {
            name: "shuffle_set",
            takes: &[&["shuffle"]],
            needs: &[SHUFFLE_SET],
            read: |fields| {
                let shuffles = fields.need("shuffle")?.yes_or_no()?;
                Ok(player(MediaPlayer::Shuffle(shuffles)))
            },
        },
        Service {
            name: "repeat_set",
            takes: &[&["repeat"]],
            needs: &[REPEAT_SET],
            read: |fields| {
                let field = fields.need("repeat")?;
                let repeat = match field.value().as_str() {
                    Some("off") => Repeat::Off,
                    Some("all") => Repeat::All,
                    Some("one") => Repeat::One,
                    _ => return Err(field.takes("`off`, `all` or `one`")),
                };
                Ok(player(MediaPlayer::Repeat(repeat)))
            },
        },
        Service {
            name: "join",
            takes: &[&["group_members"]],
            needs: &[GROUPING],
            read: |fields| {
                let others = entity_ids(fields.need("group_members")?.value())?;
                Ok(player(MediaPlayer::Join(others)))
            },
        },
        plain("unjoin", &[GROUPING], |_| Ok(player(MediaPlayer::Unjoin))),
        Service {
            name: "play_media",
            takes: &[&[ID, KIND, "media", "enqueue", "announce"]],
            needs: &[PLAY_MEDIA],
            read: |fields| {
                let (id, kind) = media(fields)?;
                let when = when(fields)?;
                Ok(player(MediaPlayer::PlayMedia(Media { id, kind, when })))
            },
        },
    ],
};

fn player(command: MediaPlayer) -> Choose {
    always(Command::MediaPlayer(command))
}

/// `MediaPlayerEntity.async_volume_up` and `async_volume_down`: the `command`
/// for one that has steps of its own, and for another one `by` more than it is
/// now.
fn by_a_step(device: &Entity, command: MediaPlayer, by: f64) -> Result<Command, ControlError> {
    if device.can(VOLUME_STEP) {
        return Ok(Command::MediaPlayer(command));
    }
    // It may be off.
    let now = device.number("volume_level");
    let now = now.ok_or(ControlError::NotSupported)?;
    let level = (now + by).clamp(0.0, 1.0);
    Ok(Command::MediaPlayer(MediaPlayer::Volume(level)))
}

/// What to play, and of which kind it is (`_promote_media_fields`).
fn media(fields: Fields<'_>) -> Result<(String, String), String> {
    let both = |fields: Fields<'_>| {
        let id = fields.need(ID)?.text()?;
        Ok((id, fields.need(KIND)?.text()?))
    };
    let given = fields.one_of(&["media", ID])?;
    fields.one_of(&["media", KIND])?;
    match given {
        Some(field) if field.name() == "media" => {
            let media = field.value().as_object();
            let media = media.ok_or_else(|| field.takes(&format!("a `{ID}` and a `{KIND}`")))?;
            both(fields.inside(media))
        }
        _ => both(fields),
    }
}

/// `enqueue`, one of the four words or as in older files yes or no, or
/// `announce`.
fn when(fields: Fields<'_>) -> Result<When, String> {
    let Some(field) = fields.one_of(&["enqueue", "announce"])? else {
        return Ok(When::AsItLikes);
    };
    if field.name() == "announce" {
        return Ok(if field.yes_or_no()? {
            When::InBetween
        } else {
            When::AsItLikes
        });
    }
    Ok(match (field.value().as_str(), field.yes_or_no()) {
        (Some("play"), _) | (_, Ok(false)) => When::Now,
        (Some("replace"), _) => When::Instead,
        (Some("next"), _) => When::Next,
        (Some("add"), _) | (_, Ok(true)) => When::Last,
        _ => return Err(field.takes("`play`, `replace`, `next` or `add`")),
    })
}
