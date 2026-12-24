// SPDX-License-Identifier: Apache-2.0
//! The page of a fan: whether it runs, how fast, and what it does by itself.

use crate::html::{self, Element};
use crate::{TestResult, pages};
use cave_home_portal::area::{Domain, Entity};
use cave_home_portal::control::{Choice, Wish};
use cave_home_portal::label::Lang;
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::EntityState;

/// The features of a fan, as Home Assistant counts them.
const SET_SPEED: u32 = 1;
const PRESET_MODE: u32 = 8;
const TURN_OFF: u32 = 16;
const TURN_ON: u32 = 32;

fn fan(state: &str, features: u32) -> EntityState {
    EntityState::on_off(state).with_number("supported_features", features.into())
}

fn device() -> Entity {
    Entity::new("fan.a", "Ding", Domain::Fan, None::<String>)
}

/// The part of the page that is about the fan.
fn panel(state: &EntityState, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::fragment(&pages(&theme, lang).panel(&device(), Some(state), None))
}

/// What the list `id` has: of each choice the value and the words, with a `*` in
/// front of the one that is chosen. `None` if there is no list.
fn list(panel: &Element, id: &str) -> Option<Vec<String>> {
    let options = panel.by_id(id)?.all("option").into_iter();
    let options = options.map(|one| {
        let chosen = one.get("selected").map_or("", |_| "*");
        let value = one.get("value").unwrap_or_default();
        format!("{chosen}{value}: {}", one.words())
    });
    Some(options.collect())
}

/// One that has said that it can be switched on and off is, on its tile and on
/// its page.
#[test]
fn a_fan_is_switched_like_a_plug() -> TestResult {
    let both = TURN_ON + TURN_OFF;
    for (features, state, status, buttons) in [
        (both, "on", "On", &["turn_off"][..]),
        (both, "off", "Off", &["turn_on"]),
        // Nobody has asked it yet.
        (both, "unknown", "Unknown", &["turn_on", "turn_off"]),
        (both, "unavailable", "Not responding", &[]),
        (TURN_ON, "off", "Off", &["turn_on"]),
        (TURN_ON, "on", "On", &[]),
        (TURN_OFF, "off", "Off", &[]),
        (0, "on", "On", &[]),
    ] {
        let state = fan(state, features);
        let theme = Theme::default_in(Lang::En);
        let tile = pages(&theme, Lang::En).tile(&device(), Some(&state));
        for place in [html::fragment(&tile)?, panel(&state, Lang::En)?] {
            let said = place.all_with_class("status");
            assert_eq!(said.first().ok_or("nothing said")?.words(), status);
            let fields = place.all("input").into_iter();
            let words = fields.filter(|one| one.get("name") == Some("action"));
            let words: Vec<_> = words.filter_map(|one| one.get("value")).collect();
            assert_eq!(words, buttons, "{features} {state:?}");
        }
    }
    Ok(())
}

/// The buttons for the speeds: of each what it sends and says, with a `*` in front
/// of the one that the fan has now.
fn buttons(panel: &Element) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    for button in panel.all("button") {
        let Some(pressed) = button.get("aria-pressed") else {
            continue;
        };
        let chosen = if pressed == "true" { "*" } else { "" };
        found.push((chosen, button.words()));
    }
    let sent = panel.all("input").into_iter();
    let sent = sent.filter(|one| one.get("name") == Some("value"));
    let sent: Vec<_> = sent.filter_map(|one| one.get("value")).collect();
    if sent.len() != found.len() {
        return Err(format!("{} buttons send {sent:?}", found.len()));
    }
    let all = found.iter().zip(sent);
    let all = all.map(|((chosen, name), value)| format!("{chosen}{value}: {name}"));
    Ok(all.collect())
}

fn at(state: &str, step: f64, percent: f64) -> EntityState {
    fan(state, SET_SPEED)
        .with_number("percentage_step", step)
        .with_number("percentage", percent)
}

/// Up to five speeds have a button each, with a word for up to three. The numbers
/// are those Home Assistant asks a fan for (`src/data/fan.ts`,
/// `fanSpeedToPercentage`).
#[test]
fn a_fan_with_a_few_speeds_has_a_button_for_each() -> TestResult {
    for (step, percent, expected) in [
        (50.0, 50.0, "*50: Low; 100: High"),
        (100.0 / 3.0, 66.0, "33: Low; *66: Medium; 100: High"),
        // As some write it.
        (33.33, 100.0, "33: Low; 66: Medium; *100: High"),
        (25.0, 25.0, "*25: 1; 50: 2; 75: 3; 100: 4"),
        (20.0, 40.0, "20: 1; *40: 2; 60: 3; 80: 4; 100: 5"),
    ] {
        let panel = panel(&at("on", step, percent), Lang::En)?;
        assert_eq!(buttons(&panel)?.join("; "), expected, "{step}");
        assert!(panel.by_id("speed").is_none());
    }
    // It is off, or has not said how fast it is.
    for state in [
        at("off", 50.0, 0.0),
        at("off", 50.0, 50.0),
        at("unknown", 50.0, 50.0),
        fan("on", SET_SPEED).with_number("percentage_step", 50.0),
    ] {
        let panel = panel(&state, Lang::En)?;
        assert_eq!(buttons(&panel)?, ["50: Low", "100: High"], "{state:?}");
    }
    for (lang, label, low) in [
        (Lang::En, "Fan speed", "Low"),
        (Lang::De, "Lüfterstufe", "Niedrig"),
        (Lang::Tr, "Fan hızı", "Düşük"),
    ] {
        let panel = panel(&at("on", 50.0, 50.0), lang)?;
        // Somebody who hears "Low" hears of what.
        let groups = panel.all_with_class("control");
        let group = groups.first().ok_or("no group")?;
        assert_eq!(group.get("role"), Some("group"));
        let named = group.get("aria-labelledby").ok_or("no name")?;
        assert_eq!(panel.by_id(named).ok_or("no label")?.words(), label);
        assert_eq!(buttons(&panel)?.first(), Some(&format!("*50: {low}")));
    }
    Ok(())
}

/// More of them would be a page full of buttons.
#[test]
fn a_fan_with_up_to_ten_speeds_has_a_list() -> TestResult {
    for (step, percent, expected) in [
        (
            100.0 / 6.0,
            83.0,
            "16: 1; 33: 2; 50: 3; 66: 4; *83: 5; 100: 6",
        ),
        (
            10.0,
            30.0,
            "10: 1; 20: 2; *30: 3; 40: 4; 50: 5; 60: 6; 70: 7; 80: 8; 90: 9; 100: 10",
        ),
    ] {
        let panel = panel(&at("on", step, percent), Lang::En)?;
        let found = list(&panel, "speed").ok_or("no list")?.join("; ");
        assert_eq!(found, expected, "{step}");
        let labels = panel.all("label");
        assert_eq!(labels.first().ok_or("no label")?.words(), "Fan speed");
    }
    let off = panel(&at("off", 10.0, 0.0), Lang::En)?;
    let found = list(&off, "speed").ok_or("no list")?;
    assert_eq!(found[0], "*: Please choose");
    Ok(())
}

/// One speed is nothing to choose from, and a fan that has not said that it can be
/// told how fast is not asked.
#[test]
fn a_fan_is_asked_for_the_speeds_it_has() -> TestResult {
    let deaf = fan("on", TURN_ON).with_number("percentage_step", 50.0);
    for state in [at("on", 100.0, 100.0), deaf] {
        let panel = panel(&state, Lang::En)?;
        assert_eq!(panel.all_with_class("control").len(), 0, "{state:?}");
        assert_eq!(Wish::read(Domain::Fan, &state, "speed", "100"), None);
    }
    let state = at("on", 100.0 / 3.0, 66.0);
    for (value, wish) in [
        ("33", Some(Wish::Speed(33))),
        ("100", Some(Wish::Speed(100))),
        ("34", None),
        ("0", None),
        ("", None),
    ] {
        assert_eq!(
            Wish::read(Domain::Fan, &state, "speed", value),
            wish,
            "{value}"
        );
    }
    Ok(())
}

/// More speeds than anybody would count are a slider, like that of a light: off
/// is another button.
#[test]
fn a_fan_with_many_speeds_has_a_slider() -> TestResult {
    let with = |state, percent: Option<f64>| {
        let state = fan(state, SET_SPEED);
        match percent {
            Some(percent) => state.with_number("percentage", percent),
            None => state,
        }
    };
    for (state, value, says, steps) in [
        (with("on", Some(40.0)), "40", "40%", ["30", "50"]),
        // It has said how far its speeds are from one another.
        (
            with("on", Some(42.0)).with_number("percentage_step", 1.0),
            "42",
            "42%",
            ["40", "50"],
        ),
        (with("off", Some(0.0)), "1", "Off", ["1", "10"]),
        (with("on", None), "1", "Unknown", ["1", "1"]),
    ] {
        let panel = panel(&state, Lang::En)?;
        let slider = panel.by_id("speed").ok_or("no slider")?;
        assert_eq!(slider.name, "input");
        assert_eq!(slider.get("value"), Some(value), "{state:?}");
        assert_eq!(slider.get("aria-valuetext"), Some(says));
        assert_eq!(
            (slider.get("min"), slider.get("max")),
            (Some("1"), Some("100"))
        );
        // A motor does not get another speed three times a second.
        assert_eq!(slider.get("data-follows"), None);
        let buttons = panel.all_with_class("step");
        let sent: Vec<_> = buttons
            .iter()
            .flat_map(|form| form.all("input"))
            .filter(|one| one.get("name") == Some("value"))
            .filter_map(|one| one.get("value"))
            .collect();
        assert_eq!(sent, steps, "{state:?}");
        let names: Vec<String> = buttons.iter().map(|one| one.words()).collect();
        assert_eq!(names, ["Slower", "Faster"]);
    }
    // How fast it is stands next to its name as well.
    let panel = panel(&with("on", Some(40.0)), Lang::En)?;
    let facts = panel.all_with_class("facts");
    assert_eq!(facts.first().ok_or("no facts")?.words(), "40%");
    let state = with("on", Some(40.0));
    for (value, wish) in [
        ("1", Some(Wish::Speed(1))),
        ("100", Some(Wish::Speed(100))),
        ("0", None),
        ("101", None),
    ] {
        assert_eq!(
            Wish::read(Domain::Fan, &state, "speed", value),
            wish,
            "{value}"
        );
    }
    Ok(())
}

/// The words of the home are for those that Home Assistant has a word for as
/// well. Every other one keeps the name that the fan has given it.
#[test]
fn a_fan_has_its_programmes_in_a_list() -> TestResult {
    let presets = ["auto", "sleep", "eco", "Ding-1"];
    let state = fan("on", PRESET_MODE)
        .with_list("preset_modes", presets)
        .with_string("preset_mode", "sleep");
    for (lang, says) in [
        (
            Lang::En,
            "auto: Automatic; *sleep: Sleep; eco: Saving energy; Ding-1: Ding-1",
        ),
        (
            Lang::De,
            "auto: Automatisch; *sleep: Schlafen; eco: Energie sparen; Ding-1: Ding-1",
        ),
        (
            Lang::Tr,
            "auto: Otomatik; *sleep: Uyku; eco: Enerji tasarrufu; Ding-1: Ding-1",
        ),
    ] {
        let panel = panel(&state, lang)?;
        let found = list(&panel, "programme").ok_or("no list")?.join("; ");
        assert_eq!(found, says);
    }
    let read = |value| Wish::read(Domain::Fan, &state, "programme", value);
    let expected = Wish::Choice(Choice::Programme, "auto".to_owned());
    assert_eq!(read("auto"), Some(expected));
    assert_eq!(read("away"), None);
    let deaf = fan("on", SET_SPEED).with_list("preset_modes", presets);
    assert!(panel(&deaf, Lang::En)?.by_id("programme").is_none());
    Ok(())
}
