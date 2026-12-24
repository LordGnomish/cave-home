// SPDX-License-Identifier: Apache-2.0
//! The page of one device.

use crate::html::{self, Element};
use crate::{FORM_TOKEN, TestResult, pages};
use cave_home_portal::area::{Domain, Entity};
use cave_home_portal::control::{Part, Wish};
use cave_home_portal::label::{Lang, Phrase};
use cave_home_portal::live;
use cave_home_portal::moment::Moment;
use cave_home_portal::page::DeviceView;
use cave_home_portal::palette::Colour;
use cave_home_portal::serving::{Address, field};
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::{ActionKind, EntityState};
use cave_home_portal::words::{self, Words};
use std::collections::{BTreeSet, HashMap};

const ID: &str = "light.floor";

/// The features of a light and a cover, as Home Assistant counts them.
const EFFECT: f64 = 4.0;
const OPEN: f64 = 1.0;
const CLOSE: f64 = 2.0;
const SET_POSITION: f64 = 4.0;
const STOP: f64 = 8.0;
const OPEN_TILT: f64 = 16.0;
const CLOSE_TILT: f64 = 32.0;
const STOP_TILT: f64 = 64.0;
const SET_TILT_POSITION: f64 = 128.0;

fn device(domain: Domain) -> Entity {
    Entity::new(ID, "Ding", domain, None::<String>)
}

/// The part of the page that is about the device.
fn panel(domain: Domain, state: &EntityState, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::fragment(&pages(&theme, lang).panel(&device(domain), Some(state), None))
}

/// A light that has said which ways it can be told a colour.
fn light(state: &str, modes: &[&str]) -> EntityState {
    EntityState::on_off(state).with_list("supported_color_modes", modes.iter().copied())
}

/// One that can do everything, and shines at 40 percent in a warm white.
fn lamp() -> EntityState {
    light("on", &["color_temp", "xy"])
        .with_number("brightness", 102.0)
        .with_number("supported_features", EFFECT)
        .with_number("min_color_temp_kelvin", 2000.0)
        .with_number("max_color_temp_kelvin", 6250.0)
        .with_number("color_temp_kelvin", 2500.0)
        .with_string("color_mode", "color_temp")
        .with_string("colour", "#ffb46b")
        .with_list("effect_list", ["Ding-1", "Ding-2"])
}

/// What has not said that it is a blind asks before it opens (entrances.rs).
fn a_blind(state: &str) -> EntityState {
    EntityState::on_off(state).with_string("device_class", "blind")
}

/// A blind that can do everything and is half way down.
fn blind() -> EntityState {
    a_blind("open")
        .with_number("position", 40.0)
        .with_number("tilt_position", 70.0)
}

/// What a form sends, by the names of its fields. A field that is in it twice
/// has no value for the server, and is an error here.
fn sent(form: &Element) -> Result<HashMap<String, String>, String> {
    let mut sent = HashMap::new();
    for one in form.everything() {
        let Some(name) = one.get("name") else {
            continue;
        };
        let value = if one.name == "select" {
            let options = one.all("option");
            let chosen = options.iter().find(|one| one.get("selected").is_some());
            chosen.and_then(|one| one.get("value")).unwrap_or_default()
        } else {
            one.get("value").ok_or("a field without a value")?
        };
        if sent.insert(name.to_owned(), value.to_owned()).is_some() {
            return Err(format!("{name} is there twice"));
        }
    }
    Ok(sent)
}

/// The words of all forms, without those of the tile's own button.
fn offered(panel: &Element) -> Result<BTreeSet<String>, String> {
    let mut words = BTreeSet::new();
    for form in panel.all("form") {
        let word = sent(form)?.remove(field::ACTION).ok_or("no action")?;
        words.insert(word);
    }
    for own in [ActionKind::TurnOn, ActionKind::TurnOff] {
        words.remove(own.word());
    }
    Ok(words)
}

/// The form that asks for `word`, the one with the field if there are several.
fn form<'a>(panel: &'a Element, word: &str) -> Result<&'a Element, String> {
    let forms = panel.all("form").into_iter();
    let mut asks: Vec<&Element> = forms
        .filter(|form| {
            form.all("input")
                .iter()
                .any(|one| one.get("name") == Some(field::ACTION) && one.get("value") == Some(word))
        })
        .collect();
    let has_a_field = |form: &&Element| {
        let fields = form.everything().into_iter();
        let mut fields = fields.filter(|one| one.name == "input" || one.name == "select");
        fields.any(|one| one.get("type") != Some("hidden"))
    };
    if asks.len() > 1 {
        asks.retain(has_a_field);
    }
    match asks.as_slice() {
        [one] => Ok(one),
        found => Err(format!("{} forms for {word:?}", found.len())),
    }
}

/// The field with the id `id`, of whatever kind.
fn field_of<'a>(panel: &'a Element, id: &str) -> Result<&'a Element, String> {
    panel.by_id(id).ok_or_else(|| format!("no {id}"))
}

fn words_of(words: &[&str]) -> BTreeSet<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

// ---- what is offered -------------------------------------------------------

/// Home Assistant, frontend, src/data/light.ts.
#[test]
fn a_light_offers_what_it_has_said_it_can_do() -> TestResult {
    let (bright, white, colour) = ("brightness", "white", "colour");
    for (modes, expected) in [
        // It has said nothing about itself.
        (&[][..], &[][..]),
        (&["onoff"], &[]),
        (&["brightness"], &[bright]),
        (&["white"], &[bright]),
        (&["color_temp"], &[bright, white]),
        (&["hs"], &[bright, colour]),
        (&["xy"], &[bright, colour]),
        (&["rgb"], &[bright, colour]),
        (&["rgbw"], &[bright, colour]),
        // It has white lamps, and has not said that it can be told a white.
        (&["rgbww"], &[bright, colour]),
        (&["hs", "white"], &[bright, colour]),
        (&["color_temp", "xy"], &[bright, white, colour]),
        (&["something new"], &[]),
    ] {
        for state in ["on", "off"] {
            let panel = panel(Domain::Light, &light(state, modes), Lang::En)?;
            assert_eq!(offered(&panel)?, words_of(expected), "{modes:?} {state}");
        }
    }
    // Effects need both: it can play some, and says which.
    let effects = ["Ding-1"];
    for (features, effects, has_them) in [
        (Some(EFFECT), &effects[..], true),
        (Some(EFFECT + 32.0), &effects, true),
        (Some(EFFECT), &[], false),
        (Some(32.0), &effects, false),
        (None, &effects, false),
    ] {
        let mut state = light("on", &["onoff"]).with_list("effect_list", effects.iter().copied());
        if let Some(features) = features {
            state = state.with_number("supported_features", features);
        }
        let words = offered(&panel(Domain::Light, &state, Lang::En)?)?;
        assert_eq!(
            words.contains("effect"),
            has_them,
            "{features:?} {effects:?}"
        );
    }
    Ok(())
}

/// Home Assistant, frontend, src/data/cover.ts. What a cover can do that does not
/// say so is a rule of its core (`CoverEntity.supported_features`).
#[test]
fn a_cover_offers_what_it_has_said_it_can_do() -> TestResult {
    let moves = ["open", "stop", "close"];
    let slats = ["open_slats", "stop_slats", "close_slats", "slats"];
    let both = [&moves[..], &["position"], &slats].concat();
    for (features, position, tilt, expected) in [
        (None, None, None, &moves[..]),
        (
            None,
            Some(40.0),
            None,
            &[&moves[..], &["position"]].concat(),
        ),
        (None, None, Some(40.0), &[&moves[..], &slats].concat()),
        (None, Some(0.0), Some(0.0), &both),
        // What it says counts, whatever it reports.
        (Some(0.0), Some(40.0), Some(40.0), &[]),
        (Some(OPEN + CLOSE), Some(40.0), None, &["open", "close"]),
        (Some(OPEN + CLOSE + STOP), None, None, &moves),
        (Some(SET_POSITION), None, None, &["position"]),
        (
            Some(OPEN_TILT + CLOSE_TILT),
            None,
            None,
            &["open_slats", "close_slats"],
        ),
        (Some(STOP_TILT), None, None, &["stop_slats"]),
        (Some(SET_TILT_POSITION), None, Some(40.0), &["slats"]),
        (Some(255.0), Some(40.0), Some(40.0), &both),
    ] {
        let mut state = a_blind("open");
        for (name, number) in [
            ("supported_features", features),
            ("position", position),
            ("tilt_position", tilt),
        ] {
            if let Some(number) = number {
                state = state.with_number(name, number);
            }
        }
        let panel = panel(Domain::Cover, &state, Lang::En)?;
        assert_eq!(offered(&panel)?, words_of(expected), "{state:?}");
    }
    Ok(())
}

/// What the page has no words for yet is not there, rather than half of it.
#[test]
fn other_devices_have_the_button_of_their_tile_and_no_more() -> TestResult {
    for domain in Domain::ALL {
        let has_a_page_of_its_own = matches!(
            domain,
            Domain::Light | Domain::Cover | Domain::Fan | Domain::MediaPlayer
        );
        if has_a_page_of_its_own {
            continue;
        }
        // A thermostat with everything Home Assistant has.
        let state = EntityState::on_off("on")
            .with_number("current_temperature", 20.0)
            .with_number("supported_features", 4095.0)
            .with_number("brightness", 7.0)
            .with_list("supported_color_modes", ["hs"])
            .with_list("effect_list", ["Ding-1"]);
        let theme = Theme::cave_home_default();
        let tile = pages(&theme, Lang::En).tile(&device(domain), Some(&state));
        let tile = html::fragment(&tile)?;
        let page = panel(domain, &state, Lang::En)?;
        let actions = |of: &Element| -> Result<Vec<_>, String> {
            let forms = of.all("form").into_iter();
            forms
                .map(|form| Ok(sent(form)?.remove(field::ACTION)))
                .collect()
        };
        assert_eq!(actions(&page)?, actions(&tile)?, "{domain:?}");
        let fields = page.everything().into_iter();
        let fields = fields.filter(|one| one.name == "input" || one.name == "select");
        for one in fields {
            assert_eq!(one.get("type"), Some("hidden"), "{domain:?}");
        }
    }
    Ok(())
}

#[test]
fn a_device_that_does_not_answer_offers_nothing_and_says_what_to_try() -> TestResult {
    let mut silent = lamp();
    silent.available = false;
    for lang in Lang::ALL {
        for (domain, state) in [
            (Domain::Light, silent.clone()),
            (Domain::Cover, EntityState::unavailable()),
        ] {
            let panel = panel(domain, &state, lang)?;
            assert_eq!(panel.all("form"), Vec::<&Element>::new());
            let says = panel.words();
            assert!(says.contains(Phrase::Unavailable.text(lang)), "{says}");
            assert!(says.contains(words::CHECK_POWER.text(lang)), "{says}");
            assert_eq!(Wish::read(domain, &state, "brightness", "40"), None);
            assert_eq!(Wish::read(domain, &state, "open", ""), None);
        }
    }
    Ok(())
}

/// Nobody knows how these are, and nothing is wrong with them: the first press
/// of a button says it.
#[test]
fn a_device_that_has_not_said_how_it_is_can_be_told_what_to_do() -> TestResult {
    let unknown = |state: EntityState| EntityState {
        state: "unknown".to_owned(),
        ..state
    };
    let mut gate = blind();
    gate.numbers.clear();
    for lang in Lang::ALL {
        for (domain, state, words, also) in [
            (
                Domain::Cover,
                gate.clone(),
                &["open", "stop", "close"][..],
                "",
            ),
            (
                Domain::Light,
                lamp(),
                &["turn_on", "turn_off"],
                "brightness",
            ),
            (Domain::Switch, gate.clone(), &["turn_on", "turn_off"], ""),
            (Domain::Lock, gate.clone(), &["lock", "unlock"], ""),
        ] {
            let state = unknown(state);
            let panel = panel(domain, &state, lang)?;
            for word in words {
                let button = form(&panel, word)?.only("button")?;
                for mark in ["disabled", "aria-disabled"] {
                    assert_eq!(button.get(mark), None, "{domain:?} {word}");
                }
            }
            assert_eq!(panel.by_id("brightness").is_some(), !also.is_empty());
            let said = panel.words();
            assert!(!said.contains(Phrase::Unavailable.text(lang)), "{said}");
            assert!(!said.contains(words::CHECK_POWER.text(lang)), "{said}");
            assert!(!said.contains(words::CHECK_BATTERY.text(lang)), "{said}");
        }
    }
    Ok(())
}

// ---- forms -----------------------------------------------------------------

/// Every part of the page works without a script: it is a form that says which
/// device, what to do and how much, brings back what the server gave, and leads
/// back to this page.
#[test]
fn everything_that_can_be_set_is_a_form() -> TestResult {
    let mut words = BTreeSet::new();
    for (domain, state) in [(Domain::Light, lamp()), (Domain::Cover, blind())] {
        for lang in Lang::ALL {
            let panel = panel(domain, &state, lang)?;
            for form in panel.all("form") {
                assert_eq!(form.get("method"), Some("post"));
                assert_eq!(form.get("action"), Some("/device/light.floor#here"));
                let mut sent = sent(form)?;
                assert_eq!(sent.remove(field::ENTITY).as_deref(), Some(ID));
                assert_eq!(sent.remove(field::TOKEN).as_deref(), Some(FORM_TOKEN));
                let word = sent.remove(field::ACTION).ok_or("no action")?;
                // What it sends as it is on the page is something the device
                // can be asked for. A list with nothing chosen in it is not
                // sent.
                let value = sent.remove(field::VALUE);
                assert!(sent.is_empty(), "{sent:?}");
                let read = Wish::read(domain, &state, &word, value.as_deref().unwrap_or(""));
                if word == "effect" {
                    assert_eq!((value.as_deref(), &read), (Some(""), &None));
                    assert!(form.only("select")?.get("required").is_some());
                } else {
                    let own = ActionKind::from_word(&word);
                    assert!(read.is_some() || own.is_some(), "{word} {value:?}");
                }
                // Something in it sends it.
                let button = form.only("button")?;
                assert_eq!(button.get("type"), Some("submit"));
                assert!(!button.words().trim().is_empty(), "{word}");
                words.insert(word);
            }
        }
    }
    assert_eq!(words.len(), 13, "{words:?}");
    Ok(())
}

/// A form can come from anywhere. The device is asked only for what its page
/// has at this moment.
#[test]
fn what_the_page_does_not_offer_cannot_be_asked_for() -> TestResult {
    let everything = [
        ("brightness", "40"),
        ("white", "40"),
        ("colour", "#00ff00"),
        ("effect", "Ding-1"),
        ("open", ""),
        ("stop", ""),
        ("close", ""),
        ("position", "40"),
        ("open_slats", ""),
        ("stop_slats", ""),
        ("close_slats", ""),
        ("slats", "40"),
    ];
    let cover = a_blind("closed").with_number("supported_features", OPEN + CLOSE);
    for (domain, state) in [
        (Domain::Light, light("on", &["onoff"])),
        (Domain::Light, light("on", &["brightness"])),
        (Domain::Light, light("off", &["hs"])),
        (Domain::Light, lamp()),
        (Domain::Cover, cover),
        (Domain::Cover, blind()),
        (Domain::Switch, lamp()),
        (Domain::Lock, EntityState::on_off("locked")),
    ] {
        let offered = offered(&panel(domain, &state, Lang::En)?)?;
        for (word, value) in everything {
            let read = Wish::read(domain, &state, word, value);
            assert_eq!(read.is_some(), offered.contains(word), "{domain:?} {word}");
        }
    }
    let (lamp, blind) = (lamp(), blind());
    for (domain, state, word, value) in [
        (Domain::Light, &lamp, "brightness", ""),
        // The slider begins at 1. Off is another button.
        (Domain::Light, &lamp, "brightness", "0"),
        (Domain::Light, &lamp, "brightness", "101"),
        (Domain::Light, &lamp, "brightness", "-1"),
        (Domain::Light, &lamp, "brightness", "4.5"),
        (Domain::Light, &lamp, "brightness", "40%"),
        (Domain::Light, &lamp, "Brightness", "40"),
        (Domain::Light, &lamp, "", "40"),
        (Domain::Light, &lamp, "white", "101"),
        (Domain::Light, &lamp, "colour", "red"),
        (Domain::Light, &lamp, "colour", "#ff00"),
        (Domain::Light, &lamp, "colour", "#ff00zz"),
        (Domain::Light, &lamp, "effect", "Ding-3"),
        (Domain::Light, &lamp, "effect", ""),
        (Domain::Light, &lamp, "turn_on", ""),
        (Domain::Cover, &blind, "position", "101"),
        (Domain::Cover, &blind, "slats", "x"),
    ] {
        assert_eq!(
            Wish::read(domain, state, word, value),
            None,
            "{word} {value}"
        );
    }
    Ok(())
}

#[test]
fn a_form_says_what_is_wanted() {
    let green = Colour::new(0, 255, 0);
    let (lamp, blind) = (lamp(), blind());
    for (domain, state, word, value, wish) in [
        (Domain::Light, &lamp, "brightness", "1", Wish::Brightness(1)),
        (
            Domain::Light,
            &lamp,
            "brightness",
            "100",
            Wish::Brightness(100),
        ),
        (
            Domain::Light,
            &lamp,
            "colour",
            "#00ff00",
            Wish::Colour(green),
        ),
        // Some browsers write large letters.
        (
            Domain::Light,
            &lamp,
            "colour",
            "#00FF00",
            Wish::Colour(green),
        ),
        (
            Domain::Light,
            &lamp,
            "effect",
            "Ding-2",
            Wish::Effect("Ding-2".to_owned()),
        ),
        (Domain::Cover, &blind, "open", "", Wish::Open(Part::Cover)),
        (Domain::Cover, &blind, "stop", "", Wish::Stop(Part::Cover)),
        (Domain::Cover, &blind, "close", "", Wish::Close(Part::Cover)),
        (
            Domain::Cover,
            &blind,
            "position",
            "0",
            Wish::Position(Part::Cover, 0),
        ),
        (
            Domain::Cover,
            &blind,
            "open_slats",
            "",
            Wish::Open(Part::Slats),
        ),
        (
            Domain::Cover,
            &blind,
            "stop_slats",
            "",
            Wish::Stop(Part::Slats),
        ),
        (
            Domain::Cover,
            &blind,
            "close_slats",
            "",
            Wish::Close(Part::Slats),
        ),
        (
            Domain::Cover,
            &blind,
            "slats",
            "100",
            Wish::Position(Part::Slats, 100),
        ),
    ] {
        assert_eq!(
            Wish::read(domain, state, word, value),
            Some(wish),
            "{word} {value}"
        );
    }
}

// ---- sliders ---------------------------------------------------------------

#[test]
fn a_slider_is_where_the_device_says_it_is() -> TestResult {
    for (lang, says) in [
        (Lang::En, "40%"),
        (Lang::De, "40\u{a0}%"),
        (Lang::Tr, "%40"),
    ] {
        let panel = panel(Domain::Light, &lamp(), lang)?;
        let slider = field_of(&panel, "brightness")?;
        let expected = [
            ("type", "range"),
            ("name", field::VALUE),
            ("min", "1"),
            ("max", "100"),
            ("value", "40"),
            // What a screen reader says instead of the bare number.
            ("aria-valuetext", says),
            ("data-follows", "yes"),
        ];
        for (name, value) in expected {
            assert_eq!(slider.get(name), Some(value), "{name}");
        }
        let around = panel.all_with_class("control");
        let around = around
            .into_iter()
            .find(|one| one.by_id("brightness").is_some())
            .ok_or("no place for it")?;
        let label = around.only("label")?;
        assert_eq!(label.get("for"), Some("brightness"));
        assert_eq!(label.words(), words::BRIGHTNESS.text(lang));
        let level = around.all_with_class("level");
        assert_eq!(level.first().map(|one| one.words()).as_deref(), Some(says));
        // With this the script says where the finger is.
        let template = around.get("data-says").ok_or("no words for a number")?;
        assert_eq!(template.replace("{}", "40"), says);
    }
    Ok(())
}

/// A handle stands somewhere on its slider even if nobody knows where it
/// belongs. Then it does not look like the others, and it does not say the
/// number where it stands to somebody who cannot see that.
#[test]
fn a_slider_says_that_nobody_knows_where_it_is() -> TestResult {
    let unknown = |domain, state: &EntityState, id: &str| -> Result<bool, String> {
        let mut looks_so = BTreeSet::new();
        for (lang, says) in Lang::ALL
            .into_iter()
            .zip(["Unknown", "Unbekannt", "Bilinmiyor"])
        {
            let panel = panel(domain, state, lang)?;
            let slider = field_of(&panel, id)?;
            assert!(slider.get("value").is_some());
            let is_unknown = slider.get("data-unknown").is_some();
            let said = slider.get("aria-valuetext") == Some(says);
            assert_eq!(said, is_unknown, "{id} {lang:?}");
            looks_so.insert(is_unknown);
        }
        Ok(looks_so.contains(&true))
    };
    assert!(!unknown(Domain::Light, &lamp(), "white")?);
    // It shows a colour, so it has no white.
    let blue = light("on", &["color_temp", "xy"])
        .with_number("color_temp_kelvin", 2500.0)
        .with_string("color_mode", "xy");
    assert!(unknown(Domain::Light, &blue, "white")?);
    // A light that is off is at the dark end, and says so.
    let off = light("off", &["color_temp"]);
    assert!(!unknown(Domain::Light, &off, "brightness")?);
    let somewhere = a_blind("open").with_number("supported_features", 4.0);
    assert!(unknown(Domain::Cover, &somewhere, "position")?);
    assert!(!unknown(Domain::Cover, &blind(), "position")?);
    Ok(())
}

/// Next to the slider of a light that is on nothing says "Off". How bright it
/// is it has perhaps not said, and then nobody knows from where to go on.
#[test]
fn a_slider_says_off_for_a_light_that_is_off_alone() -> TestResult {
    for (state, says) in [("off", Some("Off")), ("on", None), ("unknown", None)] {
        let panel = panel(Domain::Light, &light(state, &["brightness"]), Lang::En)?;
        let slider = field_of(&panel, "brightness")?;
        let said = slider.get("aria-valuetext");
        assert_eq!(said, says.or(Some("Unknown")), "{state}");
        assert_eq!(slider.get("data-unknown").is_none(), says.is_some());
        let level = panel.all_with_class("level");
        let level = level.first().ok_or("no place for it")?.words();
        assert_eq!(level, says.unwrap_or_default(), "{state}");
        for (step, can) in panel
            .all_with_class("step")
            .iter()
            .zip([false, says.is_some()])
        {
            let button = step.only("button")?;
            assert_eq!(button.get("disabled").is_none(), can, "{state}");
        }
    }
    Ok(())
}

/// Brightness comes from 0 to 255. What is on is never at 0 percent.
#[test]
fn the_brightness_is_the_one_of_home_assistant() -> TestResult {
    for (brightness, percent) in [
        (Some(255.0), "100"),
        (Some(254.0), "100"),
        (Some(128.0), "50"),
        (Some(127.0), "50"),
        (Some(3.0), "1"),
        (Some(1.0), "1"),
        (Some(0.0), "1"),
        // It has not said how bright it is.
        (None, "1"),
    ] {
        let mut state = light("on", &["brightness"]);
        if let Some(brightness) = brightness {
            state = state.with_number("brightness", brightness);
        }
        let panel = panel(Domain::Light, &state, Lang::En)?;
        assert_eq!(
            field_of(&panel, "brightness")?.get("value"),
            Some(percent),
            "{brightness:?}"
        );
    }
    Ok(())
}

/// The buttons at the ends go to the next ten: for a finger, for a key and
/// without a script.
#[test]
fn a_slider_has_a_button_for_a_step_at_each_end() -> TestResult {
    /// What the two buttons send, and how the page says that one goes no
    /// further or does nothing at all.
    type Ends = [(&'static str, Option<&'static str>); 2];
    let steps = |panel: &Element, word: &str| -> Result<Vec<_>, String> {
        let mut steps = Vec::new();
        for form in panel.all_with_class("step") {
            let sent = sent(form)?;
            if sent.get(field::ACTION).map(String::as_str) != Some(word) {
                continue;
            }
            let button = form.only("button")?;
            let marks = ["disabled", "aria-disabled"];
            let mark = marks.into_iter().find(|mark| button.get(mark).is_some());
            steps.push((sent.get(field::VALUE).cloned().unwrap_or_default(), mark));
        }
        Ok(steps)
    };
    let expected = |ends: Ends| ends.map(|(value, mark)| (value.to_owned(), mark)).to_vec();
    let end = Some("aria-disabled");
    let rows: [(f64, Ends); 7] = [
        (102.0, [("30", None), ("50", None)]),
        (115.0, [("40", None), ("50", None)]),
        (255.0, [("90", None), ("100", end)]),
        (235.0, [("90", None), ("100", None)]),
        // The darkest is 1 and not 0.
        (26.0, [("1", None), ("20", None)]),
        (13.0, [("1", None), ("10", None)]),
        (2.0, [("1", end), ("10", None)]),
    ];
    for (brightness, ends) in rows {
        let state = light("on", &["brightness"]).with_number("brightness", brightness);
        let panel = panel(Domain::Light, &state, Lang::En)?;
        assert_eq!(steps(&panel, "brightness")?, expected(ends), "{brightness}");
    }
    // A light that is off can become brighter. Darker it is not.
    let off = panel(Domain::Light, &light("off", &["brightness"]), Lang::En)?;
    let nothing = Some("disabled");
    assert_eq!(
        steps(&off, "brightness")?,
        expected([("1", nothing), ("10", None)])
    );
    for (position, ends) in [
        (Some(0.0), [("0", end), ("10", None)]),
        (Some(10.0), [("0", None), ("20", None)]),
        (Some(100.0), [("90", None), ("100", end)]),
        // Nobody knows where it is.
        (None, [("0", nothing), ("0", nothing)]),
    ] {
        let mut state = a_blind("open").with_number("supported_features", 15.0);
        if let Some(position) = position {
            state = state.with_number("position", position);
        }
        let panel = panel(Domain::Cover, &state, Lang::En)?;
        assert_eq!(steps(&panel, "position")?, expected(ends), "{position:?}");
    }
    Ok(())
}

/// A motor would start anew with every new end, so only a light follows a
/// finger that moves.
#[test]
fn only_a_light_follows_the_finger() -> TestResult {
    let follows = |panel: &Element, id: &str| -> Result<bool, String> {
        Ok(field_of(panel, id)?.get("data-follows").is_some())
    };
    let lamp = panel(Domain::Light, &lamp(), Lang::En)?;
    for id in ["brightness", "white", "colour"] {
        assert!(follows(&lamp, id)?, "{id}");
    }
    assert!(!follows(&lamp, "effect")?);
    let blind = panel(Domain::Cover, &blind(), Lang::En)?;
    for id in ["position", "slats"] {
        assert!(!follows(&blind, id)?, "{id}");
    }
    Ok(())
}

// ---- a light ---------------------------------------------------------------

/// From the warmest white the light has said it can show to the coldest. In
/// between equal steps are equal in mireds, a million by the kelvin.
#[test]
fn the_white_goes_from_the_warmest_to_the_coldest_there_is() -> TestResult {
    let kelvin =
        |state: &EntityState, value: &str| match Wish::read(Domain::Light, state, "white", value) {
            Some(Wish::Kelvin(kelvin)) => Ok(kelvin),
            other => Err(format!("{other:?}")),
        };
    // 2000 K are 500 mireds, and 6250 K are 160.
    let lamp = lamp();
    for (percent, expected) in [("0", 2000), ("25", 2410), ("50", 3030), ("100", 6250)] {
        assert_eq!(kelvin(&lamp, percent)?, expected, "{percent}");
    }
    // One that does not say, or says something that cannot be.
    let usual = light("on", &["color_temp"]);
    let odd = light("on", &["color_temp"])
        .with_number("min_color_temp_kelvin", 6500.0)
        .with_number("max_color_temp_kelvin", 0.0);
    for state in [usual, odd] {
        assert_eq!((kelvin(&state, "0")?, kelvin(&state, "100")?), (2000, 6535));
    }
    // The slider is where the light says it is: 400 of 500 to 160.
    let page = panel(Domain::Light, &lamp, Lang::En)?;
    assert_eq!(field_of(&page, "white")?.get("value"), Some("29"));
    // What it sends comes back to the same place.
    for percent in 0..=100_u32 {
        let shown = f64::from(kelvin(&lamp, &percent.to_string())?);
        let mut state = light("on", &["color_temp"]).with_string("color_mode", "color_temp");
        for (name, number) in [
            ("min_color_temp_kelvin", 2000.0),
            ("max_color_temp_kelvin", 6250.0),
            ("color_temp_kelvin", shown),
        ] {
            state = state.with_number(name, number);
        }
        let page = panel(Domain::Light, &state, Lang::En)?;
        let value = field_of(&page, "white")?.get("value").unwrap_or_default();
        assert_eq!(value, percent.to_string());
    }
    Ok(())
}

/// What a light shows now, next to its name.
#[test]
fn a_light_says_how_bright_it_is_and_in_which_colour() -> TestResult {
    let facts = |state: &EntityState, lang| -> Result<String, String> {
        let panel = panel(Domain::Light, state, lang)?;
        let facts = panel.all_with_class("facts");
        Ok(facts.iter().map(|one| one.words()).collect())
    };
    let white = |kelvin: f64| {
        light("on", &["color_temp"])
            .with_string("color_mode", "color_temp")
            .with_number("brightness", 255.0)
            .with_number("color_temp_kelvin", kelvin)
    };
    for (state, expected) in [
        (light("on", &["onoff"]), ["", "", ""]),
        (light("off", &["hs"]), ["", "", ""]),
        (
            white(2700.0),
            [
                "100% · Warm white",
                "100\u{a0}% · Warmweiß",
                "%100 · Sıcak beyaz",
            ],
        ),
        (
            white(4000.0),
            ["100% · White", "100\u{a0}% · Weiß", "%100 · Beyaz"],
        ),
        (
            white(6500.0),
            [
                "100% · Cold white",
                "100\u{a0}% · Kaltweiß",
                "%100 · Soğuk beyaz",
            ],
        ),
    ] {
        for (lang, expected) in Lang::ALL.into_iter().zip(expected) {
            assert_eq!(facts(&state, lang)?, expected, "{state:?}");
        }
    }
    // The colour is there to be seen, and has a name for whoever does not.
    for (colour, name) in [
        ("#ff0000", words::RED),
        ("#ff4020", words::RED),
        ("#ff8000", words::ORANGE),
        ("#ffd000", words::YELLOW),
        ("#00ff00", words::GREEN),
        ("#30c060", words::GREEN),
        ("#00ffd0", words::TURQUOISE),
        ("#7facff", words::BLUE),
        ("#0000ff", words::BLUE),
        ("#8000ff", words::PURPLE),
        ("#ff0090", words::PINK),
        ("#ff0020", words::RED),
        ("#fff0e0", words::PLAIN_WHITE),
        ("#000000", words::PLAIN_WHITE),
    ] {
        let state = light("on", &["xy"])
            .with_string("color_mode", "xy")
            .with_string("colour", colour);
        assert_eq!(facts(&state, Lang::En)?, name.text(Lang::En), "{colour}");
        let panel = panel(Domain::Light, &state, Lang::En)?;
        let about = panel.all_with_class("facts");
        let spot = about.first().ok_or("no facts")?.only("circle")?;
        assert_eq!(spot.get("fill"), Some(colour));
        // The field for all colours begins with it.
        assert_eq!(field_of(&panel, "colour")?.get("value"), Some(colour));
    }
    Ok(())
}

/// Few good ones, each with its name, and a field for all others.
#[test]
fn the_colours_are_buttons_with_names() -> TestResult {
    let names: [Words; 9] = [
        words::PLAIN_WHITE,
        words::RED,
        words::ORANGE,
        words::YELLOW,
        words::GREEN,
        words::TURQUOISE,
        words::BLUE,
        words::PURPLE,
        words::PINK,
    ];
    for lang in Lang::ALL {
        for (modes, has_white) in [
            (&["hs"][..], true),
            (&["hs", "white"], true),
            // The white has a slider of its own.
            (&["hs", "color_temp"], false),
        ] {
            let page = panel(Domain::Light, &light("on", modes), lang)?;
            let colours = page.all_with_class("colours");
            let colours = colours.first().ok_or("no colours")?;
            let buttons = colours.all("button");
            let captions: Vec<String> = buttons.iter().map(|one| one.words()).collect();
            let expected = names.iter().skip(usize::from(!has_white));
            let expected: Vec<&str> = expected.map(|name| name.text(lang)).collect();
            assert_eq!(captions, expected, "{modes:?}");
            for form in colours.all("form") {
                let value = sent(form)?.remove(field::VALUE).ok_or("no value")?;
                assert_eq!(form.only("circle")?.get("fill"), Some(&*value));
            }
        }
        let page = panel(Domain::Light, &light("off", &["hs"]), lang)?;
        let field = field_of(&page, "colour")?;
        assert_eq!(field.get("type"), Some("color"));
        assert_eq!(field.get("value"), Some("#ffffff"));
    }
    // White is the lamp for it, if there is one besides the coloured ones.
    let white =
        |modes: &[&str]| Wish::read(Domain::Light, &light("on", modes), "colour", "#ffffff");
    assert_eq!(white(&["hs", "white"]), Some(Wish::WhiteLamp));
    let mixed = Wish::Colour(Colour::new(255, 255, 255));
    assert_eq!(white(&["rgbw"]), Some(mixed));
    Ok(())
}

#[test]
fn the_effects_are_a_list_with_the_one_that_plays() -> TestResult {
    let names = |list: &Element| -> Vec<String> {
        list.all("option").iter().map(|one| one.words()).collect()
    };
    let chosen = |list: &Element| -> Vec<String> {
        let options = list.all("option").into_iter();
        let options = options.filter(|one| one.get("selected").is_some());
        options.map(Element::words).collect()
    };
    for lang in Lang::ALL {
        let page = panel(Domain::Light, &lamp(), lang)?;
        let list = field_of(&page, "effect")?;
        let none = words::CHOOSE_EFFECT.text(lang);
        assert_eq!(names(list), [none, "Ding-1", "Ding-2"]);
        assert_eq!(chosen(list), [none]);
        // Nobody can choose that.
        assert!(list.all("option")[0].get("disabled").is_some());
        let plays = lamp().with_string("effect", "Ding-2");
        let page = panel(Domain::Light, &plays, lang)?;
        let list = field_of(&page, "effect")?;
        assert_eq!(names(list), ["Ding-1", "Ding-2"]);
        assert_eq!(chosen(list), ["Ding-2"]);
    }
    // One that is not in the list is none.
    let odd = lamp().with_string("effect", "Ding-9");
    let page = panel(Domain::Light, &odd, Lang::En)?;
    assert_eq!(
        chosen(field_of(&page, "effect")?),
        [words::CHOOSE_EFFECT.text(Lang::En)]
    );
    Ok(())
}

// ---- a cover ---------------------------------------------------------------

/// `canOpen`, `canClose` and `canStop` of Home Assistant (frontend,
/// `src/data/cover.ts`). A button that does nothing at the moment is there and
/// says so.
#[test]
fn the_buttons_of_a_cover_say_what_they_would_do() -> TestResult {
    let at = |state: &str, position: Option<f64>| {
        let shown = EntityState::on_off(state).with_number("supported_features", 11.0);
        match position {
            Some(position) => shown.with_number("position", position),
            None => shown,
        }
    };
    let guess = |state: &str| at(state, None).with_string("assumed_state", "yes");
    for (state, opens, closes) in [
        // Nobody knows how far it is open, and that may be a little.
        (at("open", None), true, true),
        (at("closed", None), true, false),
        (at("opening", None), false, true),
        (at("closing", None), true, false),
        (at("open", Some(40.0)), true, true),
        (at("open", Some(100.0)), false, true),
        (at("closed", Some(0.0)), true, false),
        // It has not come to its end yet, and is on its way.
        (at("opening", Some(40.0)), false, true),
        (at("closing", Some(40.0)), true, false),
        // It may be somewhere else than it says.
        (guess("open"), true, true),
        (guess("closed"), true, true),
    ] {
        let panel = panel(Domain::Cover, &state, Lang::En)?;
        for (word, wish, does_something) in [
            ("open", Wish::Open(Part::Cover), opens),
            ("close", Wish::Close(Part::Cover), closes),
            // Nobody knows for sure that it stands still.
            ("stop", Wish::Stop(Part::Cover), true),
        ] {
            let button = form(&panel, word)?.only("button")?;
            assert_eq!(
                button.get("aria-disabled").is_none(),
                does_something,
                "{word} {state:?}"
            );
            assert_eq!(button.get("disabled"), None);
            assert_eq!(wish.is_done(&state), !does_something, "{word} {state:?}");
        }
    }
    // Everything else is asked for however it is.
    assert!(!Wish::Position(Part::Cover, 40).is_done(&blind()));
    assert!(!Wish::Brightness(40).is_done(&lamp()));
    Ok(())
}

/// Slats are open at 100 and closed at 0, if the blind does not say something
/// else: many are level in the middle, and closed when they are turned to either
/// side (`isFullyOpenTilt` and `isFullyClosedTilt` in the same file).
#[test]
fn slats_are_open_where_the_blind_says_so() -> TestResult {
    let in_the_middle = (Some(50.0), &["0", "100"][..]);
    let the_other_way = (Some(0.0), &["100"][..]);
    for (tilt, (open_at, closed_at), opens, closes) in [
        (0.0, (None, &[][..]), true, false),
        (40.0, (None, &[]), true, true),
        (100.0, (None, &[]), false, true),
        (0.0, in_the_middle, true, false),
        (40.0, in_the_middle, true, true),
        (50.0, in_the_middle, false, true),
        (100.0, in_the_middle, true, false),
        (0.0, the_other_way, false, true),
        (100.0, the_other_way, true, false),
    ] {
        let mut state = a_blind("closed")
            .with_number("tilt_position", tilt)
            .with_list("closed_tilt_positions", closed_at.iter().copied());
        if let Some(open_at) = open_at {
            state = state.with_number("open_tilt_position", open_at);
        }
        let panel = panel(Domain::Cover, &state, Lang::En)?;
        for (word, wish, does_something) in [
            ("open_slats", Wish::Open(Part::Slats), opens),
            ("close_slats", Wish::Close(Part::Slats), closes),
            ("stop_slats", Wish::Stop(Part::Slats), true),
        ] {
            let button = form(&panel, word)?.only("button")?;
            assert_eq!(
                button.get("aria-disabled").is_none(),
                does_something,
                "{word} {tilt} {open_at:?}"
            );
            assert_eq!(wish.is_done(&state), !does_something, "{word} {tilt}");
        }
    }
    Ok(())
}

#[test]
fn a_cover_says_how_far_it_is_open() -> TestResult {
    for (position, says) in [
        (40.0, "Open40%"),
        // The word says it all.
        (100.0, "Open"),
        (0.0, "Closed"),
    ] {
        let state = a_blind("open").with_number("position", position);
        let panel = panel(Domain::Cover, &state, Lang::En)?;
        let about = panel.all_with_class("about");
        let about = about.first().ok_or("nothing about it")?.words();
        assert_eq!(about, format!("Ding{says}"));
        let slider = field_of(&panel, "position")?;
        assert_eq!(slider.get("value"), Some(&*position.to_string()));
        assert_eq!(slider.get("min"), Some("0"));
    }
    Ok(())
}

// ---- the page --------------------------------------------------------------

#[test]
fn a_page_says_since_when() -> TestResult {
    let moment = |days_ago, year, month, day, hour, minute| Moment {
        days_ago,
        year,
        month,
        day,
        hour,
        minute,
    };
    let said = |moment, lang| -> Result<String, String> {
        let theme = Theme::default_in(lang);
        let state = EntityState::on_off("on");
        let device = device(Domain::Switch);
        let html = pages(&theme, lang).panel(&device, Some(&state), Some(moment));
        let panel = html::fragment(&html)?;
        let hints = panel.all_with_class("hint");
        Ok(hints.iter().map(|one| one.words()).collect())
    };
    for (moment, en, de, tr) in [
        (
            moment(0, 2026, 12, 23, 14, 5),
            "Last change: 14:05",
            "Letzte Änderung: 14:05",
            "Son değişiklik: 14:05",
        ),
        (
            moment(1, 2026, 12, 22, 0, 0),
            "Last change: yesterday, 0:00",
            "Letzte Änderung: gestern, 0:00",
            "Son değişiklik: dün, 0:00",
        ),
        (
            moment(2, 2026, 12, 21, 9, 30),
            "Last change: 21 December, 9:30",
            "Letzte Änderung: 21. Dezember, 9:30",
            "Son değişiklik: 21 Aralık, 9:30",
        ),
        // The clock may have been set back since.
        (
            moment(-1, 2026, 12, 24, 6, 5),
            "Last change: tomorrow, 6:05",
            "Letzte Änderung: morgen, 6:05",
            "Son değişiklik: yarın, 6:05",
        ),
        // The new year is nothing special,
        (
            moment(60, 2025, 11, 8, 23, 59),
            "Last change: 8 November, 23:59",
            "Letzte Änderung: 8. November, 23:59",
            "Son değişiklik: 8 Kasım, 23:59",
        ),
        // but a year ago is.
        (
            moment(364, 2025, 1, 1, 7, 7),
            "Last change: 1 January 2025, 7:07",
            "Letzte Änderung: 1. Januar 2025, 7:07",
            "Son değişiklik: 1 Ocak 2025, 7:07",
        ),
    ] {
        for (lang, expected) in [(Lang::En, en), (Lang::De, de), (Lang::Tr, tr)] {
            assert_eq!(said(moment, lang)?, expected);
        }
    }
    Ok(())
}

#[test]
fn the_page_has_the_device_and_what_belongs_to_it() -> TestResult {
    let motion = Entity::new(
        "binary_sensor.a",
        "Ding",
        Domain::BinarySensor,
        None::<String>,
    );
    let others = [
        Entity::new("sensor.warm", "Ding-1", Domain::Sensor, None::<String>),
        Entity::new("light.spot", "Ding-2", Domain::Light, None::<String>),
        // It has not said anything yet.
        Entity::new("sensor.new", "Ding-3", Domain::Sensor, None::<String>),
    ];
    let warm = EntityState::on_off("21.4")
        .with_number("value", 21.4)
        .with_string("unit", "°C");
    let states = HashMap::from([
        (
            "binary_sensor.a".to_owned(),
            EntityState::on_off("on").with_string("device_class", "motion"),
        ),
        ("sensor.warm".to_owned(), warm),
        ("light.spot".to_owned(), EntityState::on_off("off")),
    ]);
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let view = DeviceView {
            device: &motion,
            changed: None,
            past: None,
            others: &others,
            states: &states,
            rooms: &[],
        };
        let page = html::document(&pages(&theme, lang).device(&view))?;
        assert_eq!(
            page.only("title")?.words(),
            format!("Ding – {}", theme.brand)
        );
        assert_eq!(page.only("h1")?.words(), "Ding");
        // Its part of the page is what an event replaces.
        let here = page.by_id("here").ok_or("the device is not there")?;
        assert_eq!(here.get("data-entity"), Some("binary_sensor.a"));
        assert!(here.words().contains(words::DETECTED.text(lang)));
        let name = here.get("aria-labelledby").and_then(|id| page.by_id(id));
        assert_eq!(name.map(Element::words).as_deref(), Some("Ding"));
        // The others are tiles, as at home. Their buttons lead back here.
        let section = page.all("section")[1];
        assert_eq!(section.only("h2")?.words(), words::SAME_DEVICE.text(lang));
        let tiles = section.all("li");
        let ids: Vec<_> = tiles.iter().map(|one| one.get("data-entity")).collect();
        assert_eq!(
            ids,
            [Some("sensor.warm"), Some("light.spot"), Some("sensor.new")]
        );
        assert!(tiles[0].words().contains("21"));
        let place = tiles[1].get("id").ok_or("a tile without a place")?;
        let action = tiles[1].only("form")?.get("action");
        assert_eq!(action, Some(&*format!("/device/binary_sensor.a#{place}")));
        // The way back.
        let back = page.only("nav")?.only("a")?;
        assert_eq!(back.get("href"), Some("/"));
        assert_eq!(back.words(), theme.brand);
        // The script knows where the forms go and where the events are.
        let body = page.only("body")?;
        assert_eq!(body.get("data-forms"), Some("/device/binary_sensor.a"));
        assert_eq!(
            body.get("data-events"),
            Some("/events?page=/device/binary_sensor.a")
        );
    }
    // Most devices are one thing.
    let theme = Theme::cave_home_default();
    let view = DeviceView {
        device: &motion,
        changed: None,
        past: None,
        others: &[],
        states: &states,
        rooms: &[],
    };
    let page = html::document(&pages(&theme, Lang::En).device(&view))?;
    assert_eq!(page.all("section").len(), 1);
    Ok(())
}

/// The part of the page that an event brings is the one the page has.
#[test]
fn the_event_for_the_page_is_its_part_about_the_device() {
    let lamp_state = lamp();
    let moment = Moment {
        days_ago: 1,
        year: 2026,
        month: 12,
        day: 22,
        hour: 7,
        minute: 0,
    };
    let device = device(Domain::Light);
    let states = HashMap::from([(ID.to_owned(), lamp_state.clone())]);
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let pages = pages(&theme, lang);
        let view = DeviceView {
            device: &device,
            changed: Some(moment),
            past: None,
            others: &[],
            states: &states,
            rooms: &[],
        };
        let panel = pages.panel(&device, Some(&lamp_state), Some(moment));
        let around = format!("aria-labelledby=\"device\">{panel}</section>");
        assert!(pages.device(&view).contains(&around));
        let event = live::panel_changed(&pages, &device, Some(&lamp_state), Some(moment));
        let text = panel.replace('\\', "\\\\").replace('"', "\\\"");
        assert_eq!(
            event,
            format!("data: {{\"entity\":\"{ID}\",\"html\":\"{text}\"}}\n\n")
        );
    }
}

// ---- where it is -----------------------------------------------------------

/// A tile leads to the page of its device. Its button stays what it is.
#[test]
fn a_tile_leads_to_the_page_of_its_device() -> TestResult {
    let theme = Theme::cave_home_default();
    for domain in Domain::ALL {
        for state in [None, Some(EntityState::on_off("on"))] {
            let tile = pages(&theme, Lang::En).tile(&device(domain), state.as_ref());
            let tile = html::fragment(&tile)?;
            if domain == Domain::Scene && state.is_some() {
                // All of it is one button.
                assert_eq!(tile.all("a"), Vec::<&Element>::new());
                continue;
            }
            let link = tile.only("a")?;
            assert_eq!(link.get("href"), Some("/device/light.floor"), "{domain:?}");
            assert_eq!(link.words(), "Ding");
            assert_eq!(tile.only("h3")?.words(), "Ding");
        }
    }
    Ok(())
}

#[test]
fn a_page_has_one_address_and_an_address_one_page() {
    for (address, path, forms, events) in [
        (Address::Home, "/", "/action", "/events"),
        (
            Address::Device("light.floor_2".to_owned()),
            "/device/light.floor_2",
            "/device/light.floor_2",
            "/events?page=/device/light.floor_2",
        ),
        (
            Address::Device("a b/ü?#%\n".to_owned()),
            "/device/a%20b%2F%C3%BC%3F%23%25%0A",
            "/device/a%20b%2F%C3%BC%3F%23%25%0A",
            "/events?page=/device/a%20b%2F%C3%BC%3F%23%25%0A",
        ),
        (
            Address::Room("wohn_zimmer".to_owned()),
            "/room/wohn_zimmer",
            "/room/wohn_zimmer",
            "/events?page=/room/wohn_zimmer",
        ),
        (
            Address::Room("ü/a".to_owned()),
            "/room/%C3%BC%2Fa",
            "/room/%C3%BC%2Fa",
            "/events?page=/room/%C3%BC%2Fa",
        ),
    ] {
        assert_eq!(address.path(), path);
        assert_eq!(address.forms(), forms);
        assert_eq!(address.events(), events);
        assert_eq!(Address::of(path), Some(address.clone()));
        let query = events.split_once('?').map(|(_, query)| query);
        assert_eq!(Address::of_events(query), Some(address));
    }
    for other in [
        "",
        "/device",
        "/device/",
        "/device/a/b",
        "/device/a b",
        "/device/%61",
        "/device/%C3",
        "/device/%c3%bc",
        "/device/%zz",
        "/device/%4",
        "/devices/a",
        "device/a",
        "//device/a",
        "/room",
        "/room/",
        "/room/a/b",
        "/rooms/a",
        "/room//device/a",
    ] {
        assert_eq!(Address::of(other), None, "{other:?}");
    }
    for other in [
        "",
        "page",
        "page=",
        "device=light.a",
        "page=/nowhere",
        "x&page=/",
    ] {
        assert_eq!(Address::of_events(Some(other)), None, "{other:?}");
    }
}
