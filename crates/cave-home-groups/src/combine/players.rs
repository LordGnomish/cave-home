// SPDX-License-Identifier: Apache-2.0
//! Several loudspeakers as one.

use super::{Members, Mode, Shown, attributes, is_known, on_or_off};
use cave_home_hub::feature::media_player as player;
use serde_json::json;

/// The states a player can have (`MediaPlayerState`).
const STATES: [&str; 7] = [
    "off",
    "on",
    "idle",
    "playing",
    "paused",
    "standby",
    "buffering",
];

/// To announce something, and to play it later, which this home does not ask
/// for (`MEDIA_ANNOUNCE`, `MEDIA_ENQUEUE`).
const ANNOUNCE: u32 = 1_048_576;
const ENQUEUE: u32 = 2_097_152;

/// Whoever has one of these has a use for the others.
const TOGETHER: [u32; 10] = [
    player::CLEAR_PLAYLIST,
    player::NEXT_TRACK | player::PREVIOUS_TRACK,
    player::PAUSE | player::PLAY | player::STOP,
    player::PLAY_MEDIA,
    player::SEEK,
    player::SHUFFLE_SET,
    player::TURN_ON | player::TURN_OFF,
    player::VOLUME_MUTE | player::VOLUME_SET | player::VOLUME_STEP,
    ANNOUNCE,
    ENQUEUE,
];

pub fn players(members: &Members<'_>) -> Shown {
    let state = || {
        let first = members.0.first()?.state.as_str();
        if members.0.iter().all(|one| one.state == first) {
            return STATES.contains(&first).then(|| first.to_owned());
        }
        let is_on = members
            .0
            .iter()
            .any(|one| is_known(one) && one.state != "off");
        Some(on_or_off(is_on))
    };
    let any = |group: &&u32| !members.that_can(u64::from(**group)).0.is_empty();
    let together = TOGETHER.iter().filter(any);
    let features = together.fold(0, |all, group| all | group);
    Shown {
        is_available: members.is_available(),
        state: members.are_known(Mode::Any).then(state).flatten(),
        attributes: attributes([("supported_features", Some(json!(features)))]),
    }
}
