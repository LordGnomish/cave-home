// SPDX-License-Identifier: Apache-2.0
//! The services of `media_player` (`components/media_player/services.py` of
//! Home Assistant).

use crate::support::{OneDevice, TestResult};
use cave_home_hub::command::{Command, Media, MediaPlayer, Repeat, When};
use cave_home_hub::feature::media_player::{
    CLEAR_PLAYLIST, GROUPING, NEXT_TRACK, PAUSE, PLAY, PLAY_MEDIA, PREVIOUS_TRACK, REPEAT_SET,
    SEEK, SELECT_SOUND_MODE, SELECT_SOURCE, SHUFFLE_SET, STOP, TURN_OFF, TURN_ON, VOLUME_MUTE,
    VOLUME_SET, VOLUME_STEP,
};
use serde_json::{Value, json};
use std::time::Duration;

/// A service that takes nothing, what the player needs for it, and what it is
/// asked for.
const PLAIN: [(&str, u32, MediaPlayer); 11] = [
    ("turn_on", TURN_ON, MediaPlayer::On),
    ("turn_off", TURN_OFF, MediaPlayer::Off),
    ("media_play", PLAY, MediaPlayer::Play),
    ("media_pause", PAUSE, MediaPlayer::Pause),
    ("media_stop", STOP, MediaPlayer::Stop),
    ("media_next_track", NEXT_TRACK, MediaPlayer::Next),
    (
        "media_previous_track",
        PREVIOUS_TRACK,
        MediaPlayer::Previous,
    ),
    ("clear_playlist", CLEAR_PLAYLIST, MediaPlayer::ClearPlaylist),
    ("volume_up", VOLUME_STEP, MediaPlayer::VolumeUp),
    ("volume_down", VOLUME_STEP, MediaPlayer::VolumeDown),
    ("unjoin", GROUPING, MediaPlayer::Unjoin),
];

/// The others, with what they are called with.
fn with_a_value() -> Vec<(&'static str, Value, u32, MediaPlayer)> {
    let radio = |when| {
        MediaPlayer::PlayMedia(Media {
            id: "https://radio.example.org/a".to_owned(),
            kind: "music".to_owned(),
            when,
        })
    };
    let seek = Duration::from_millis(90_500);
    vec![
        (
            "volume_set",
            json!({ "volume_level": "0.35" }),
            VOLUME_SET,
            MediaPlayer::Volume(0.35),
        ),
        (
            "volume_mute",
            json!({ "is_volume_muted": true }),
            VOLUME_MUTE,
            MediaPlayer::Mute(true),
        ),
        (
            "media_seek",
            json!({ "seek_position": 90.5 }),
            SEEK,
            MediaPlayer::Seek(seek),
        ),
        (
            "select_source",
            json!({ "source": "HDMI 1" }),
            SELECT_SOURCE,
            MediaPlayer::Source("HDMI 1".to_owned()),
        ),
        (
            "select_sound_mode",
            json!({ "sound_mode": "Night" }),
            SELECT_SOUND_MODE,
            MediaPlayer::SoundMode("Night".to_owned()),
        ),
        (
            "shuffle_set",
            json!({ "shuffle": "no" }),
            SHUFFLE_SET,
            MediaPlayer::Shuffle(false),
        ),
        (
            "repeat_set",
            json!({ "repeat": "one" }),
            REPEAT_SET,
            MediaPlayer::Repeat(Repeat::One),
        ),
        (
            "repeat_set",
            json!({ "repeat": "all" }),
            REPEAT_SET,
            MediaPlayer::Repeat(Repeat::All),
        ),
        (
            "repeat_set",
            json!({ "repeat": "off" }),
            REPEAT_SET,
            MediaPlayer::Repeat(Repeat::Off),
        ),
        (
            "join",
            json!({ "group_members": ["media_player.bath", "Media_Player.Hall"] }),
            GROUPING,
            MediaPlayer::Join(vec![
                "media_player.bath".to_owned(),
                "media_player.hall".to_owned(),
            ]),
        ),
        (
            "play_media",
            json!({
                "media_content_id": "https://radio.example.org/a",
                "media_content_type": "music",
            }),
            PLAY_MEDIA,
            radio(When::AsItLikes),
        ),
        // The way the pages of Home Assistant write it.
        (
            "play_media",
            json!({ "enqueue": "next", "media": {
                "media_content_id": "https://radio.example.org/a",
                "media_content_type": "music",
                "metadata": { "title": "Radio A" },
            }}),
            PLAY_MEDIA,
            radio(When::Next),
        ),
    ]
}

#[tokio::test]
async fn a_player_does_what_it_has_said_it_can() -> TestResult {
    let mut player = OneDevice::new("media_player")?;
    let plain = PLAIN.map(|(service, needs, command)| (service, json!({}), needs, command));
    for (service, data, needs, expected) in plain.into_iter().chain(with_a_value()) {
        player.says("playing", &json!({ "supported_features": needs }))?;
        let command = player.asks(service, &data).await?;
        assert_eq!(command, Command::MediaPlayer(expected), "{service} {data}");
        // Louder and quieter there are two ways.
        let others = !needs & !(if needs == VOLUME_STEP { VOLUME_SET } else { 0 });
        let everything_else = json!({ "supported_features": others & 0x7f_ffff });
        for looks in [everything_else, json!({})] {
            player.says("playing", &looks)?;
            let said = player.refuses(service, &data).await?;
            assert!(
                said.contains("the device cannot do that"),
                "{service}: {said}"
            );
        }
    }
    Ok(())
}

/// One that knows no steps of its own is told a volume, as long as it says how
/// loud it is.
#[tokio::test]
async fn louder_and_quieter_go_by_a_tenth() -> TestResult {
    let mut player = OneDevice::new("media_player")?;
    for (level, louder, quieter) in [(0.5, 0.6, 0.4), (0.95, 1.0, 0.85), (0.05, 0.15, 0.0)] {
        let looks = json!({ "supported_features": VOLUME_SET, "volume_level": level });
        player.says("playing", &looks)?;
        for (service, expected) in [("volume_up", louder), ("volume_down", quieter)] {
            let command = player.asks(service, &json!({})).await?;
            let Command::MediaPlayer(MediaPlayer::Volume(volume)) = command else {
                return Err(format!("{command:?}").into());
            };
            assert!((volume - expected).abs() < 1e-9, "{level}: {volume}");
        }
    }
    // How loud one is does not mean that it can be made louder.
    let looks = json!({ "supported_features": PLAY, "volume_level": 0.5 });
    player.says("playing", &looks)?;
    for service in ["volume_up", "volume_down"] {
        let said = player.refuses(service, &json!({})).await?;
        assert!(said.contains("the device cannot do that"), "{said}");
    }
    player.says("off", &json!({ "supported_features": VOLUME_SET }))?;
    let den = player.home.areas().create("Den")?;
    player.home.entities().set_area(&player.id, Some(&den.id))?;
    for service in ["volume_up", "volume_down"] {
        let said = player.refuses(service, &json!({})).await?;
        assert!(said.contains("the device cannot do that"), "{said}");
        // Whoever makes a room louder does not mean what is off there.
        let services = player.home.services();
        let room = Some(json!({ "area_id": den.id }));
        let made = services.call("media_player", service, room, None, false);
        made.await?;
        assert!(player.asked.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn a_toggle_and_play_pause_go_by_the_state() -> TestResult {
    let mut player = OneDevice::new("media_player")?;
    let looks = json!({ "supported_features": TURN_ON | TURN_OFF | PLAY | PAUSE });
    for (state, toggled, play_pause) in [
        ("off", MediaPlayer::On, MediaPlayer::Play),
        ("idle", MediaPlayer::Off, MediaPlayer::Play),
        // It was one that is off, as long as Home Assistant had such a state.
        ("standby", MediaPlayer::Off, MediaPlayer::Play),
        ("paused", MediaPlayer::Off, MediaPlayer::Play),
        ("playing", MediaPlayer::Off, MediaPlayer::Pause),
    ] {
        player.says(state, &looks)?;
        let command = player.asks("toggle", &json!({})).await?;
        assert_eq!(command, Command::MediaPlayer(toggled), "{state}");
        let command = player.asks("media_play_pause", &json!({})).await?;
        assert_eq!(command, Command::MediaPlayer(play_pause), "{state}");
    }
    // Both ways are needed.
    for (service, one, other) in [
        ("toggle", TURN_ON, TURN_OFF),
        ("media_play_pause", PLAY, PAUSE),
    ] {
        for can in [one, other] {
            player.says("playing", &json!({ "supported_features": can }))?;
            player.refuses(service, &json!({})).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn something_is_played_now_next_or_in_between() -> TestResult {
    let mut player = OneDevice::new("media_player")?;
    player.says("playing", &json!({ "supported_features": PLAY_MEDIA }))?;
    let song = |more: Value| {
        let mut data = json!({ "media_content_id": "7", "media_content_type": "track" });
        for (name, value) in more.as_object().into_iter().flatten() {
            data[name] = value.clone();
        }
        data
    };
    for (data, when) in [
        (json!({}), When::AsItLikes),
        (json!({ "enqueue": "play" }), When::Now),
        (json!({ "enqueue": "replace" }), When::Instead),
        (json!({ "enqueue": "next" }), When::Next),
        (json!({ "enqueue": "add" }), When::Last),
        (json!({ "enqueue": true }), When::Last),
        (json!({ "enqueue": false }), When::Now),
        (json!({ "announce": true }), When::InBetween),
        (json!({ "announce": false }), When::AsItLikes),
    ] {
        let command = player.asks("play_media", &song(data.clone())).await?;
        let Command::MediaPlayer(MediaPlayer::PlayMedia(media)) = command else {
            return Err(format!("{command:?}").into());
        };
        assert_eq!((media.id.as_str(), media.kind.as_str()), ("7", "track"));
        assert_eq!(media.when, when, "{data}");
    }
    for (data, why) in [
        (
            json!({ "media_content_id": "7" }),
            "needs a `media_content_type`",
        ),
        (json!({ "media": {} }), "needs a `media_content_id`"),
        (
            json!({ "media": {}, "media_content_type": "track" }),
            "either `media` or `media_content_type`",
        ),
        (json!({ "media": "7" }), "for `media`"),
        (
            song(json!({ "media": {} })),
            "either `media` or `media_content_id`",
        ),
        (
            song(json!({ "enqueue": "next", "announce": true })),
            "either `enqueue` or `announce`",
        ),
        (
            song(json!({ "enqueue": "later" })),
            "`play`, `replace`, `next` or `add` for `enqueue`",
        ),
        (song(json!({ "extra": {} })), "does not take `extra`"),
    ] {
        let said = player.refuses("play_media", &data).await?;
        assert!(said.contains(why), "{data}: {said}");
    }
    Ok(())
}

#[tokio::test]
async fn what_means_nothing_to_a_player_is_refused() -> TestResult {
    let player = OneDevice::new("media_player")?;
    player.says("playing", &json!({ "supported_features": 0x7f_ffff }))?;
    for (service, data, why) in [
        ("volume_set", json!({}), "needs a `volume_level`"),
        (
            "volume_set",
            json!({ "volume_level": 1.01 }),
            "0 to 1 for `volume_level`",
        ),
        (
            "media_seek",
            json!({ "seek_position": -1 }),
            "for `seek_position`",
        ),
        (
            "repeat_set",
            json!({ "repeat": "twice" }),
            "`off`, `all` or `one` for `repeat`",
        ),
        ("join", json!({ "group_members": "bath" }), "no entity id"),
        ("join", json!({}), "needs a `group_members`"),
        (
            "select_source",
            json!({ "source": null }),
            "a text for `source`",
        ),
    ] {
        let said = player.refuses(service, &data).await?;
        assert!(said.contains(why), "{service} {data}: {said}");
    }
    Ok(())
}
