// SPDX-License-Identifier: Apache-2.0
//! The page of something that plays: what it plays, its buttons, how loud it is
//! and where the sound comes from.

use crate::html::{self, Element};
use crate::{TestResult, pages};
use cave_home_portal::area::{Domain, Entity};
use cave_home_portal::control::{Choice, Wish};
use cave_home_portal::label::Lang;
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::{ActionKind, EntityState};

/// The features of a player, as Home Assistant counts them.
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

/// Everything about what it plays.
const TRACKS: u32 = PAUSE + PREVIOUS_TRACK + NEXT_TRACK + STOP + PLAY;

fn player(state: &str, features: u32) -> EntityState {
    EntityState::on_off(state).with_number("supported_features", features.into())
}

fn device() -> Entity {
    Entity::new(
        "media_player.a",
        "Ding",
        Domain::MediaPlayer,
        None::<String>,
    )
}

/// The part of the page that is about the player.
fn panel(state: &EntityState, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::fragment(&pages(&theme, lang).panel(&device(), Some(state), None))
}

fn tile(state: &EntityState, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::fragment(&pages(&theme, lang).tile(&device(), Some(state)))
}

/// What the forms in `place` ask for, in their order, and what their buttons say.
fn asked(place: &Element) -> Result<Vec<(String, String)>, String> {
    let forms = place.all("form").into_iter();
    forms
        .map(|form| {
            let mut fields = form.all("input").into_iter();
            let word = fields.find(|one| one.get("name") == Some("action"));
            let word = word.and_then(|one| one.get("value")).ok_or("no word")?;
            Ok((word.to_owned(), form.only("button")?.words()))
        })
        .collect()
}

fn words(place: &Element) -> Result<Vec<String>, String> {
    let asked = asked(place)?.into_iter();
    Ok(asked.map(|(word, _)| word).collect())
}

/// What the buttons of `panel` ask for. All of them stand in one line.
fn in_one_line(panel: &Element) -> Result<Vec<String>, String> {
    let lines = panel.all_with_class("moves");
    let line = lines.first().map(|line| words(line)).transpose()?;
    let line = line.unwrap_or_default();
    let all = words(panel)?;
    if line == all {
        Ok(line)
    } else {
        Err(format!("{line:?} in the line of {all:?}"))
    }
}

/// `computeMediaControls` in `src/data/media-player.ts` of Home Assistant. A
/// player that is on and does not say whether it plays has both buttons.
#[test]
fn the_buttons_of_a_player_go_by_what_it_does() -> TestResult {
    for (state, buttons) in [
        ("playing", &["previous", "pause", "next"][..]),
        ("paused", &["previous", "play", "next"]),
        ("idle", &["play"]),
        ("on", &["play", "pause"]),
        ("buffering", &[]),
        ("off", &[]),
        ("standby", &[]),
        ("unknown", &[]),
        ("unavailable", &[]),
    ] {
        assert_eq!(
            in_one_line(&panel(&player(state, TRACKS), Lang::En)?)?,
            buttons,
            "{state}"
        );
        // It may do something else than it says.
        if state != "unavailable" {
            let guess = player(state, TRACKS).with_string("assumed_state", "yes");
            let all = ["previous", "play", "pause", "next", "stop"];
            assert_eq!(in_one_line(&panel(&guess, Lang::En)?)?, all, "{state}");
        }
    }
    // It has those that it can do.
    for (feature, word, state) in [
        (PAUSE, "pause", "playing"),
        (PREVIOUS_TRACK, "previous", "playing"),
        (NEXT_TRACK, "next", "paused"),
        (STOP, "stop", "paused"),
        (PLAY, "play", "paused"),
    ] {
        let kind = ActionKind::from_word(word).ok_or("no such word")?;
        for (features, has_it) in [(feature, true), (TRACKS - feature, false)] {
            let state = player(state, features);
            let words = in_one_line(&panel(&state, Lang::En)?)?;
            assert_eq!(words.contains(&word.to_owned()), has_it, "{word}");
            let wish = Wish::read(Domain::MediaPlayer, &state, word, "");
            assert_eq!(wish, has_it.then_some(Wish::Player(kind)), "{word}");
        }
    }
    // To stop is for one that cannot wait.
    let without = |feature| player("playing", TRACKS - feature);
    let buttons = in_one_line(&panel(&without(PAUSE), Lang::En)?)?;
    assert_eq!(buttons, ["previous", "next", "stop"]);
    let buttons = in_one_line(&panel(&without(PLAY), Lang::En)?)?;
    assert_eq!(buttons, ["previous", "pause", "next"]);
    let nothing = EntityState::on_off("playing");
    assert_eq!(in_one_line(&panel(&nothing, Lang::En)?)?, [""; 0]);
    Ok(())
}

/// Two of the buttons are a drawing. Whoever cannot see it hears what it does.
#[test]
fn every_button_of_a_player_has_a_name() -> TestResult {
    for (lang, names) in [
        (
            Lang::En,
            ["Previous track", "Play", "Pause", "Next track", "Stop"],
        ),
        (
            Lang::De,
            [
                "Vorheriger Titel",
                "Abspielen",
                "Pause",
                "Nächster Titel",
                "Stopp",
            ],
        ),
        (
            Lang::Tr,
            [
                "Önceki parça",
                "Oynat",
                "Duraklat",
                "Sonraki parça",
                "Durdur",
            ],
        ),
    ] {
        let state = player("playing", TRACKS).with_string("assumed_state", "yes");
        let panel = panel(&state, lang)?;
        let asked = asked(&panel)?.into_iter();
        let found: Vec<String> = asked.map(|(_, name)| name).collect();
        assert_eq!(found, names);
        // They stand together, in the order of a remote control.
        let row = panel.all_with_class("moves");
        assert_eq!(row.first().ok_or("no row")?.all("form").len(), names.len());
        let drawings = panel.all("button").into_iter();
        let drawings = drawings.map(|button| button.all("svg").len());
        assert_eq!(drawings.collect::<Vec<_>>(), [1, 0, 0, 1, 0]);
    }
    Ok(())
}

/// What can be switched off has that on its tile. A loudspeaker that is always on
/// has what people want of it: silence, and the music back.
#[test]
fn the_tile_of_a_player_has_one_button() -> TestResult {
    let switched = TURN_ON + TURN_OFF;
    for (features, state, button) in [
        (
            switched + TRACKS,
            "playing",
            Some(("turn_off", "Turn off: Ding")),
        ),
        (switched + TRACKS, "off", Some(("turn_on", "Turn on: Ding"))),
        (TRACKS, "playing", Some(("pause", "Pause: Ding"))),
        (TRACKS, "paused", Some(("play", "Play: Ding"))),
        (TRACKS, "idle", Some(("play", "Play: Ding"))),
        (TRACKS, "on", Some(("play", "Play: Ding"))),
        (TRACKS, "buffering", None),
        (TRACKS, "off", None),
        (PLAY, "playing", None),
        (PAUSE, "paused", None),
        // This one can only be switched on, and plays now.
        (TURN_ON + TRACKS, "playing", Some(("pause", "Pause: Ding"))),
        (VOLUME_SET, "playing", None),
    ] {
        let tile = tile(&player(state, features), Lang::En)?;
        let expected: Vec<(String, String)> = button
            .into_iter()
            .map(|(word, name)| (word.to_owned(), name.to_owned()))
            .collect();
        assert_eq!(asked(&tile)?, expected, "{features} {state}");
    }
    Ok(())
}

#[test]
fn a_player_says_whether_it_plays_and_what() -> TestResult {
    let status = |state: &EntityState, lang| -> Result<String, String> {
        let tile = tile(state, lang)?;
        let status = tile.all_with_class("status");
        Ok(status.first().ok_or("it says nothing")?.words())
    };
    for (state, says) in [
        ("playing", ["Playing", "Läuft", "Oynatılıyor"]),
        ("paused", ["Paused", "Pause", "Duraklatıldı"]),
        ("idle", ["On", "An", "Açık"]),
        ("off", ["Off", "Aus", "Kapalı"]),
    ] {
        for (lang, says) in Lang::ALL.into_iter().zip(says) {
            assert_eq!(status(&player(state, 0), lang)?, says, "{state}");
        }
    }
    let song = |state| {
        player(state, 0)
            .with_string("media_title", "Lied-1")
            .with_string("media_artist", "Band-1")
            .with_string("app_name", "App-1")
    };
    let kind = |state: EntityState, kind| state.with_string("media_content_type", kind);
    let only = |name: &str, value: &str| player("playing", 0).with_string(name, value);
    for (state, says) in [
        // The description goes by what it is (`computeMediaDescription`).
        (kind(song("playing"), "music"), &["Lied-1", "Band-1"][..]),
        (kind(song("paused"), "music"), &["Lied-1", "Band-1"]),
        (
            kind(song("playing"), "playlist").with_string("media_playlist", "Liste-1"),
            &["Lied-1", "Liste-1"],
        ),
        (kind(song("playing"), "playlist"), &["Lied-1", "Band-1"]),
        (
            kind(song("playing"), "tvshow").with_string("media_series_title", "Serie-1"),
            &["Lied-1", "Serie-1"],
        ),
        (
            kind(song("playing"), "channel").with_string("media_channel", "Sender-1"),
            &["Lied-1", "Sender-1"],
        ),
        (kind(song("playing"), "movie"), &["Lied-1", "App-1"]),
        (song("playing"), &["Lied-1", "App-1"]),
        (only("app_name", "App-1"), &["App-1"]),
        // An address is no title.
        (only("media_title", "https://example.org/a.mp3"), &[]),
        // The same twice says no more than once.
        (
            only("media_title", "Radio-1").with_string("app_name", "Radio-1"),
            &["Radio-1"],
        ),
        // It is over.
        (kind(song("idle"), "music"), &[]),
        (kind(song("off"), "music"), &[]),
    ] {
        let panel = panel(&state, Lang::En)?;
        let facts = panel.all_with_class("facts").into_iter();
        let facts: Vec<String> = facts.map(Element::words).collect();
        assert_eq!(facts, says, "{state:?}");
        for one in panel.all_with_class("facts") {
            // It may be written from right to left.
            assert_eq!(one.get("dir"), Some("auto"));
        }
    }
    Ok(())
}

/// The slider goes along with the finger, and the buttons at its ends go by five
/// percent: ten are a lot for an ear.
#[test]
fn how_loud_a_player_is() -> TestResult {
    let loud = |level: f64| player("playing", VOLUME_SET).with_number("volume_level", level);
    for (level, value, says, steps) in [
        (0.4, "40", "40%", ["35", "45"]),
        (0.42, "42", "42%", ["40", "45"]),
        (0.38, "38", "38%", ["35", "40"]),
        (0.0, "0", "0%", ["0", "5"]),
        (1.0, "100", "100%", ["95", "100"]),
        (0.98, "98", "98%", ["95", "100"]),
    ] {
        let panel = panel(&loud(level), Lang::En)?;
        let slider = panel.by_id("volume").ok_or("no slider")?;
        assert_eq!(slider.get("value"), Some(value));
        assert_eq!(slider.get("aria-valuetext"), Some(says));
        assert_eq!(
            (slider.get("min"), slider.get("max")),
            (Some("0"), Some("100"))
        );
        assert!(slider.get("data-follows").is_some());
        let buttons = panel.all_with_class("step");
        let found: Vec<_> = buttons
            .iter()
            .flat_map(|form| form.all("input"))
            .filter(|one| one.get("name") == Some("value"))
            .filter_map(|one| one.get("value"))
            .collect();
        assert_eq!(found, steps, "{level}");
        // The script goes on from where the slider is.
        let by: Vec<_> = buttons.iter().map(|one| one.get("data-step")).collect();
        assert_eq!(by, [Some("-5"), Some("5")]);
        let names: Vec<String> = buttons.iter().map(|one| one.words()).collect();
        assert_eq!(names, ["Quieter", "Louder"]);
    }
    let label = |lang| -> Result<String, String> {
        let panel = panel(&loud(0.4), lang)?;
        let labels = panel.all("label");
        Ok(labels.first().ok_or("no label")?.words())
    };
    assert_eq!(label(Lang::De)?, "Lautstärke");
    assert_eq!(label(Lang::Tr)?, "Ses düzeyi");
    // Nobody knows how loud it is.
    let panel = panel(&player("playing", VOLUME_SET), Lang::En)?;
    let slider = panel.by_id("volume").ok_or("no slider")?;
    assert_eq!(slider.get("aria-valuetext"), Some("Unknown"));
    // A form says how loud, and nothing beyond.
    for (value, wish) in [
        ("0", Some(Wish::Volume(0))),
        ("40", Some(Wish::Volume(40))),
        ("100", Some(Wish::Volume(100))),
        ("101", None),
        ("-1", None),
        ("", None),
    ] {
        let read = Wish::read(Domain::MediaPlayer, &loud(0.4), "volume", value);
        assert_eq!(read, wish, "{value}");
    }
    Ok(())
}

/// Some only go by steps of their own, like a remote control.
#[test]
fn a_player_without_a_number_becomes_louder_and_quieter() -> TestResult {
    let steps = player("playing", VOLUME_STEP);
    let panel_of = panel(&steps, Lang::En)?;
    assert!(panel_of.by_id("volume").is_none());
    let expected = [("quieter", "Quieter"), ("louder", "Louder")];
    let expected = expected.map(|(word, name)| (word.to_owned(), name.to_owned()));
    assert_eq!(asked(&panel_of)?, expected);
    for (word, wish) in [("quieter", Wish::Quieter), ("louder", Wish::Louder)] {
        let read = |state: &EntityState| Wish::read(Domain::MediaPlayer, state, word, "");
        assert_eq!(read(&steps), Some(wish));
        // One that has the slider has no need of them.
        assert_eq!(read(&player("playing", VOLUME_STEP + VOLUME_SET)), None);
    }
    Ok(())
}

#[test]
fn a_player_can_be_silent() -> TestResult {
    let muted = |state: EntityState| state.with_string("is_volume_muted", "yes");
    for features in [VOLUME_SET + VOLUME_MUTE, VOLUME_STEP + VOLUME_MUTE] {
        let loud = player("playing", features).with_number("volume_level", 0.4);
        for (lang, to_silence, to_sound) in [
            (Lang::En, "Mute", "Sound on"),
            (Lang::De, "Ton aus", "Ton an"),
            (Lang::Tr, "Sesi kapat", "Sesi aç"),
        ] {
            let last = |state: &EntityState| -> Result<_, String> {
                asked(&panel(state, lang)?)?
                    .pop()
                    .ok_or_else(|| "no button".to_owned())
            };
            let expected = ("mute".to_owned(), to_silence.to_owned());
            assert_eq!(last(&loud)?, expected);
            let expected = ("unmute".to_owned(), to_sound.to_owned());
            assert_eq!(last(&muted(loud.clone()))?, expected);
        }
        for (word, wish) in [("mute", Wish::Mute(true)), ("unmute", Wish::Mute(false))] {
            let is_now = word == "unmute";
            let state = if is_now {
                muted(loud.clone())
            } else {
                loud.clone()
            };
            let read = Wish::read(Domain::MediaPlayer, &state, word, "");
            assert_eq!(read.as_ref(), Some(&wish), "{word}");
            // Somebody was faster. It is as wanted.
            let other = if is_now {
                loud.clone()
            } else {
                muted(loud.clone())
            };
            let read = Wish::read(Domain::MediaPlayer, &other, word, "");
            assert!(read.is_some_and(|wish| wish.is_done(&other)), "{word}");
            assert!(!wish.is_done(&state), "{word}");
        }
    }
    // The slider says why nothing is to be heard, and stays where it is.
    let state = muted(player("playing", VOLUME_SET + VOLUME_MUTE)).with_number("volume_level", 0.4);
    for (lang, says) in Lang::ALL.into_iter().zip(["Muted", "Stumm", "Sessiz"]) {
        let panel = panel(&state, lang)?;
        let slider = panel.by_id("volume").ok_or("no slider")?;
        assert_eq!(slider.get("value"), Some("40"));
        assert_eq!(slider.get("aria-valuetext"), Some(says));
        let level = panel.all_with_class("level");
        assert_eq!(level.first().ok_or("no level")?.words(), says);
    }
    // One that cannot be silenced has no button for it.
    let panel = panel(&player("playing", VOLUME_SET), Lang::En)?;
    assert!(!words(&panel)?.contains(&"mute".to_owned()));
    Ok(())
}

/// What is off has no volume, but for one that may do something else than it says.
#[test]
fn a_player_that_is_off_is_not_loud() -> TestResult {
    let all = TRACKS + VOLUME_SET + VOLUME_MUTE;
    for (state, has_it) in [
        ("playing", true),
        ("idle", true),
        ("on", true),
        ("buffering", true),
        ("off", false),
        ("standby", false),
        ("unknown", false),
    ] {
        let has = |state: &EntityState| -> Result<bool, String> {
            Ok(panel(state, Lang::En)?.by_id("volume").is_some())
        };
        assert_eq!(has(&player(state, all))?, has_it, "{state}");
        let guess = player(state, all).with_string("assumed_state", "yes");
        assert!(has(&guess)?, "{state}");
    }
    Ok(())
}

/// The names are those of the device. Many a television goes on when somebody
/// chooses one.
#[test]
fn a_player_has_its_sources_in_a_list() -> TestResult {
    let sources = ["HDMI 1", "Radio-1", "<b>"];
    let with = |state, features| {
        player(state, features)
            .with_list("source_list", sources)
            .with_string("source", "Radio-1")
    };
    for (lang, label) in Lang::ALL.into_iter().zip(["Source", "Quelle", "Kaynak"]) {
        for state in ["playing", "off"] {
            let panel = panel(&with(state, SELECT_SOURCE), lang)?;
            let list = panel.by_id("source").ok_or("no list")?;
            let options = list.all("option");
            let found: Vec<String> = options.iter().map(|one| one.words()).collect();
            assert_eq!(found, sources, "{state}");
            let mut chosen = options.iter().filter(|one| one.get("selected").is_some());
            assert_eq!(
                chosen.next().map(|one| one.words()).as_deref(),
                Some("Radio-1")
            );
            let labels = panel.all("label").into_iter();
            let mut labels = labels.filter(|one| one.get("for") == Some("source"));
            assert_eq!(labels.next().map(Element::words).as_deref(), Some(label));
        }
    }
    let state = with("playing", SELECT_SOURCE);
    let read = |value| Wish::read(Domain::MediaPlayer, &state, "source", value);
    let expected = Wish::Choice(Choice::Source, "HDMI 1".to_owned());
    assert_eq!(read("HDMI 1"), Some(expected));
    assert_eq!(read("HDMI 2"), None);
    // One that has not said that it can be told, and one with nothing to choose.
    assert!(
        panel(&with("playing", PLAY), Lang::En)?
            .by_id("source")
            .is_none()
    );
    let one = player("playing", SELECT_SOURCE).with_list("source_list", ["TV"]);
    assert!(panel(&one, Lang::En)?.by_id("source").is_none());
    Ok(())
}
