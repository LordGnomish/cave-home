// SPDX-License-Identifier: Apache-2.0
//! Something that plays: a loudspeaker, a television, a radio. What it can be
//! asked for, how loud it is, and what it plays.
//!
//! A player says what it can do with `supported_features`. The page has the
//! buttons that the frontend of Home Assistant has for that
//! (`src/data/media-player.ts` and
//! `src/dialogs/more-info/controls/more-info-media_player.ts`).

use crate::area::Domain;
use crate::control::{features, nearest};
use crate::viewmodel::{self, ActionKind, EntityState};

/// `MediaPlayerEntityFeature`
/// (`homeassistant/components/media_player/const.py`).
const PAUSE: u32 = 1;
const VOLUME_SET: u32 = 4;
const VOLUME_MUTE: u32 = 8;
const PREVIOUS_TRACK: u32 = 16;
const NEXT_TRACK: u32 = 32;
const TURN_ON: u32 = 128;
const TURN_OFF: u32 = 256;
const VOLUME_STEP: u32 = 1024;
const SELECT_SOURCE: u32 = 2048;
const STOP: u32 = 4096;
const PLAY: u32 = 16384;

/// How loud something plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    /// In percent, `None` if nobody knows.
    pub now: Option<u8>,
    /// Whether it can be told how loud. If not it becomes louder and quieter by
    /// steps of its own.
    pub can_be_set: bool,
    /// Whether it is silent now, `None` if it cannot be silenced.
    pub is_muted: Option<bool>,
}

/// Whether it can do `kind`, as it says itself.
pub(crate) fn can(state: &EntityState, kind: ActionKind) -> bool {
    let feature = match kind {
        ActionKind::TurnOn => TURN_ON,
        ActionKind::TurnOff => TURN_OFF,
        ActionKind::Play => PLAY,
        ActionKind::Pause => PAUSE,
        ActionKind::Stop => STOP,
        ActionKind::Next => NEXT_TRACK,
        ActionKind::Previous => PREVIOUS_TRACK,
        _ => return false,
    };
    has(state, feature)
}

fn has(state: &EntityState, feature: u32) -> bool {
    features(state).is_some_and(|features| features & feature != 0)
}

/// Whether it may do something else than it says.
fn is_a_guess(state: &EntityState) -> bool {
    state.text("assumed_state").is_some()
}

/// The buttons of its page, in the order of a remote control
/// (`computeMediaControls`). To stop is for one that cannot wait
/// (`removeSecondaryStopControl`), and for one of which nobody knows what it
/// does.
pub(crate) fn buttons(state: &EntityState) -> Vec<ActionKind> {
    use ActionKind::{Next, Pause, Play, Previous, Stop};
    let token = state.token();
    let does = |any_of: &[&str]| is_a_guess(state) || any_of.contains(&&*token);
    let has_a_track = does(&["playing", "paused"]);
    let buttons = [
        (Previous, has_a_track),
        // One that is only "on" does not say whether it plays.
        (Play, does(&["paused", "idle", "on"])),
        (Pause, does(&["playing", "on"])),
        (Next, has_a_track),
        (Stop, has_a_track),
    ];
    let buttons = buttons.into_iter();
    let buttons = buttons.filter(|(kind, is_there)| *is_there && can(state, *kind));
    let mut buttons: Vec<_> = buttons.map(|(kind, _)| kind).collect();
    let can_wait = buttons.iter().any(|kind| matches!(kind, Play | Pause));
    buttons.retain(|kind| *kind != Stop || !can_wait || is_a_guess(state));
    buttons
}

/// How loud it is, `None` for one that is off or cannot be told.
pub(crate) fn volume(state: &EntityState) -> Option<Volume> {
    let is_on = viewmodel::is_on(Domain::MediaPlayer, state) || is_a_guess(state);
    let can_be_set = has(state, VOLUME_SET);
    let level = state.number("volume_level");
    let volume = Volume {
        now: level.map(|level| nearest(level * 100.0)),
        can_be_set,
        is_muted: has(state, VOLUME_MUTE).then(|| state.text("is_volume_muted").is_some()),
    };
    (is_on && (can_be_set || has(state, VOLUME_STEP))).then_some(volume)
}

/// Where the sound can come from.
pub(crate) fn sources(state: &EntityState) -> Vec<String> {
    if has(state, SELECT_SOURCE) {
        state.list("source_list").to_vec()
    } else {
        Vec::new()
    }
}

/// What it plays: a song and who sings it, a film and where it is from
/// (`computeMediaDescription`).
pub(crate) fn plays(state: &EntityState) -> Vec<&str> {
    let is_playing = ["playing", "paused", "buffering", "on"].contains(&&*state.token());
    if !is_playing {
        // Many a player still says what it has played last.
        return Vec::new();
    }
    let text = |name| state.text(name);
    // An address says nothing to anybody.
    let title = text("media_title").filter(|title| !title.starts_with("http"));
    let about = match text("media_content_type") {
        Some("music" | "image") => text("media_artist"),
        Some("playlist") => text("media_playlist").or_else(|| text("media_artist")),
        Some("tvshow") => text("media_series_title"),
        Some("channel") => text("media_channel"),
        _ => text("app_name"),
    };
    let about = about.filter(|about| Some(*about) != title);
    title.into_iter().chain(about).collect()
}
