// SPDX-License-Identifier: Apache-2.0
//! The page of a thermostat: how warm it is, how warm it is to be, and two large
//! buttons for half a degree.

use crate::html::{self, Element};
use crate::{TestResult, pages};
use cave_home_portal::area::{Domain, Entity};
use cave_home_portal::label::Lang;
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::EntityState;
use std::collections::BTreeSet;

/// The features of a thermostat, as Home Assistant counts them.
const ONE_TEMPERATURE: f64 = 1.0;
const TWO_TEMPERATURES: f64 = 2.0;
const FAN: f64 = 8.0;
const PRESET: f64 = 16.0;

/// The part of the page that is about the thermostat.
fn panel(state: &EntityState, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    let device = Entity::new("climate.a", "Ding", Domain::Climate, None::<String>);
    html::fragment(&pages(&theme, lang).panel(&device, Some(state), None))
}

/// One that is to be 21.5 degrees warm, and is not yet.
fn heater() -> EntityState {
    EntityState::on_off("heat")
        .with_number("supported_features", ONE_TEMPERATURE)
        .with_number("current_temperature", 20.55)
        .with_number("temperature", 21.5)
}

/// The words of all forms.
fn offered(panel: &Element) -> BTreeSet<&str> {
    let fields = panel.all("input").into_iter();
    let actions = fields.filter(|one| one.get("name") == Some("action"));
    actions.filter_map(|one| one.get("value")).collect()
}

/// The buttons at both ends of the field `id`: what they send, and whether they
/// go any further.
fn steps(panel: &Element, id: &str) -> Result<Vec<(String, bool)>, String> {
    let mut steps = Vec::new();
    for form in panel.all_with_class("step") {
        let value = |name: &str| {
            let mut fields = form.all("input").into_iter();
            let field = fields.find(|one| one.get("name") == Some(name))?;
            field.get("value").map(str::to_owned)
        };
        if value("action").as_deref() != Some(id) {
            continue;
        }
        let further = form.only("button")?.get("aria-disabled").is_none();
        steps.push((value("value").ok_or("no value")?, further));
    }
    Ok(steps)
}

#[test]
fn a_thermostat_says_how_warm_it_is_and_how_warm_it_is_to_be() -> TestResult {
    for (lang, is, wanted, says) in [
        (Lang::En, "Now", "Wanted", ["20.6°", "21.5°"]),
        (Lang::De, "Jetzt", "Gewünscht", ["20,6°", "21,5°"]),
        (Lang::Tr, "Şimdi", "İstenen", ["20,6°", "21,5°"]),
    ] {
        let panel = panel(&heater(), lang)?;
        let numbers: Vec<String> = panel
            .all_with_class("degrees")
            .into_iter()
            .map(Element::words)
            .collect();
        assert_eq!(numbers, says);
        assert!(panel.words().contains(is), "{}", panel.words());
        let field = panel.by_id("temperature").ok_or("no field")?;
        assert_eq!(field.get("type"), Some("range"));
        assert_eq!(field.get("aria-valuetext"), Some(says[1]));
        // A thermostat is asked when the finger lets go, and not on the way.
        assert_eq!(field.get("data-follows"), None);
        let labels = panel.all("label").into_iter();
        let mut labels = labels.filter(|one| one.get("for") == Some("temperature"));
        assert_eq!(labels.next().map(Element::words).as_deref(), Some(wanted));
    }
    // One without a thermometer says the other half.
    let mut blind = heater();
    blind
        .numbers
        .retain(|(name, _)| name != "current_temperature");
    let panel = panel(&blind, Lang::En)?;
    assert!(!panel.words().contains("Now"), "{}", panel.words());
    assert_eq!(panel.all_with_class("degrees").len(), 1);
    assert!(!panel.words().contains("Not responding"));
    Ok(())
}

/// The next half degree, or as much of it as the device can do.
#[test]
fn a_button_is_half_a_degree() -> TestResult {
    let further = |value: &str| (value.to_owned(), true);
    let end = |value: &str| (value.to_owned(), false);
    for (wanted, step, limits, expected) in [
        (21.5, None, None, [further("21"), further("22")]),
        (21.3, None, None, [further("21"), further("21.5")]),
        // Steps of the device that are too small for a thumb,
        (21.5, Some(0.1), None, [further("21"), further("22")]),
        // that do not add up to half a degree,
        (21.6, Some(0.2), None, [further("21"), further("22.2")]),
        // and that are larger.
        (21.0, Some(1.0), None, [further("20"), further("22")]),
        (21.0, Some(0.0), None, [further("20.5"), further("21.5")]),
        // Home Assistant goes from 7 to 35 when a device says nothing.
        (7.0, None, None, [end("7"), further("7.5")]),
        (35.0, None, None, [further("34.5"), end("35")]),
        (
            16.2,
            None,
            Some((16.0, 30.0)),
            [further("16"), further("16.5")],
        ),
        (30.0, None, Some((16.0, 30.0)), [further("29.5"), end("30")]),
        // It was set at the device, below what it lets others set.
        (5.0, None, None, [end("5"), further("7")]),
    ] {
        let mut state = heater();
        state.numbers.retain(|(name, _)| name != "temperature");
        state = state.with_number("temperature", wanted);
        if let Some(step) = step {
            state = state.with_number("target_temp_step", step);
        }
        if let Some((least, most)) = limits {
            state = state.with_number("min_temp", least);
            state = state.with_number("max_temp", most);
        }
        let panel = panel(&state, Lang::En)?;
        let what = format!("{wanted} by {step:?} in {limits:?}");
        assert_eq!(steps(&panel, "temperature")?, expected, "{what}");
    }
    // They say what they do, and not only by a sign.
    for (lang, says) in [
        (Lang::En, ["Colder", "Warmer"]),
        (Lang::De, ["Kälter", "Wärmer"]),
        (Lang::Tr, ["Daha soğuk", "Daha sıcak"]),
    ] {
        let panel = panel(&heater(), lang)?;
        let buttons = panel.all_with_class("step").into_iter();
        let words: Vec<String> = buttons.map(Element::words).collect();
        assert_eq!(words, says);
        for step in panel.all_with_class("step") {
            assert_eq!(step.all_with_class("unseen").len(), 0);
        }
    }
    Ok(())
}

/// A finger can choose what the device takes, and nothing else.
#[test]
fn the_slider_of_a_thermostat_has_its_limits_and_steps() -> TestResult {
    for (least, most, step, expected) in [
        (None, None, None, ["7", "35", "0.5"]),
        (Some(16.0), Some(30.0), Some(1.0), ["16", "30", "1"]),
        (Some(4.5), Some(28.3), Some(0.5), ["4.5", "28", "0.5"]),
        // Steps count from zero.
        (Some(4.5), Some(28.0), Some(1.0), ["5", "28", "1"]),
        (Some(5.0), Some(30.0), Some(0.1), ["5", "30", "0.1"]),
    ] {
        let mut state = heater();
        for (name, value) in [
            ("min_temp", least),
            ("max_temp", most),
            ("target_temp_step", step),
        ] {
            if let Some(value) = value {
                state = state.with_number(name, value);
            }
        }
        let panel = panel(&state, Lang::En)?;
        let field = panel.by_id("temperature").ok_or("no field")?;
        let said = ["min", "max", "step"].map(|name| field.get(name).unwrap_or_default());
        assert_eq!(said, expected);
        assert_eq!(field.get("value"), Some("21.5"));
    }
    Ok(())
}

/// An air conditioner that heats below the first temperature and cools above the
/// second one.
#[test]
fn a_thermostat_can_stay_between_two_temperatures() -> TestResult {
    let state = EntityState::on_off("heat_cool")
        .with_number("supported_features", TWO_TEMPERATURES)
        .with_number("current_temperature", 21.0)
        .with_number("target_temp_low", 19.0)
        .with_number("target_temp_high", 24.5);
    for (lang, labels) in [
        (Lang::En, ["Not colder than", "Not warmer than"]),
        (Lang::De, ["Nicht kälter als", "Nicht wärmer als"]),
        (Lang::Tr, ["En az", "En çok"]),
    ] {
        let panel = panel(&state, lang)?;
        assert_eq!(offered(&panel), BTreeSet::from(["high", "low"]));
        let found: Vec<String> = panel.all("label").into_iter().map(Element::words).collect();
        assert_eq!(found, labels);
    }
    let panel = panel(&state, Lang::En)?;
    let numbers = panel.all_with_class("degrees").into_iter();
    let numbers: Vec<String> = numbers.map(Element::words).collect();
    assert_eq!(
        numbers,
        ["21°", "19°", "24.5°"],
        "how warm it is is there once"
    );
    // Neither goes beyond the other.
    for (id, least, most) in [("low", "7", "24.5"), ("high", "19", "35")] {
        let field = panel.by_id(id).ok_or("no field")?;
        assert_eq!(
            (field.get("min"), field.get("max")),
            (Some(least), Some(most))
        );
    }
    // One that can do both has the one it has said (Home Assistant,
    // ha-state-control-climate-temperature.ts).
    let both = ONE_TEMPERATURE + TWO_TEMPERATURES;
    for (temperature, expected) in [(Some(20.0), &["temperature"][..]), (None, &["high", "low"])] {
        let mut state = state.clone();
        state
            .numbers
            .retain(|(name, _)| name != "supported_features");
        state = state.with_number("supported_features", both);
        if let Some(temperature) = temperature {
            state = state.with_number("temperature", temperature);
        }
        let panel = self::panel(&state, Lang::En)?;
        assert_eq!(offered(&panel), expected.iter().copied().collect());
    }
    Ok(())
}

/// Home Assistant, core 2026.5.2, `components/climate/const.py`.
#[test]
fn a_thermostat_offers_what_it_has_said_it_can_do() -> TestResult {
    let all = |features: f64| {
        let mut state = heater();
        state
            .numbers
            .retain(|(name, _)| name != "supported_features");
        state
            .with_number("supported_features", features)
            .with_list("hvac_modes", ["heat", "off"])
            .with_list("preset_modes", ["none", "eco"])
            .with_list("fan_modes", ["auto", "low"])
    };
    for (state, words) in [
        (heater(), &["temperature"][..]),
        // Which modes it has it need not say twice.
        (all(0.0), &["mode"]),
        (all(ONE_TEMPERATURE), &["mode", "temperature"]),
        (all(PRESET), &["mode", "programme"]),
        (all(FAN), &["fan_speed", "mode"]),
        // One mode is nothing to choose from.
        (heater().with_list("hvac_modes", ["heat"]), &["temperature"]),
        // It has not said how warm it is to be: many do not while they are off.
        (
            EntityState::on_off("off")
                .with_number("supported_features", 1.0)
                .with_list("hvac_modes", ["heat", "off"]),
            &["mode"],
        ),
        (EntityState::unavailable(), &[]),
    ] {
        let panel = panel(&state, Lang::En)?;
        assert_eq!(
            offered(&panel),
            words.iter().copied().collect(),
            "{state:?}"
        );
    }
    Ok(())
}

/// The value and the words of each choice in the list `id`, and the one that is
/// chosen.
fn list(panel: &Element, id: &str) -> Result<(Vec<(String, String)>, Option<String>), String> {
    let list = panel.by_id(id).ok_or_else(|| format!("no {id}"))?;
    let of = |one: &Element| {
        let value = one.get("value").unwrap_or_default().to_owned();
        (value, one.words())
    };
    let options = list.all("option");
    let chosen = options.iter().find(|one| one.get("selected").is_some());
    let chosen = chosen.map(|one| of(one).0);
    Ok((options.iter().map(|one| of(one)).collect(), chosen))
}

/// The words of Home Assistant are for programs. What a device calls by another
/// name keeps that.
#[test]
fn a_list_of_a_thermostat_is_in_the_words_of_the_home() -> TestResult {
    let state = heater()
        .with_number("target_temp_step", 0.5)
        .with_list(
            "hvac_modes",
            [
                "off",
                "heat",
                "cool",
                "heat_cool",
                "auto",
                "dry",
                "fan_only",
                "eco",
            ],
        )
        .with_list(
            "preset_modes",
            [
                "none", "eco", "away", "boost", "comfort", "home", "sleep", "activity", "Ding-1",
            ],
        )
        .with_list(
            "fan_modes",
            ["on", "off", "auto", "low", "medium", "high", "Ding-2"],
        )
        .with_string("preset_mode", "eco")
        .with_string("fan_mode", "Ding-2");
    let mut state = state;
    state
        .numbers
        .retain(|(name, _)| name != "supported_features");
    let state = state.with_number("supported_features", ONE_TEMPERATURE + PRESET + FAN);
    for (lang, id, label, chosen, words) in [
        // Nobody has another one than these seven. "Off" is the last.
        (
            Lang::En,
            "mode",
            "Mode",
            "heat",
            &[
                "Automatic",
                "Heating and cooling",
                "Heating",
                "Cooling",
                "Drying",
                "Fan only",
                "Off",
            ][..],
        ),
        (
            Lang::De,
            "mode",
            "Betriebsart",
            "heat",
            &[
                "Automatisch",
                "Heizen und kühlen",
                "Heizen",
                "Kühlen",
                "Entfeuchten",
                "Nur Lüfter",
                "Aus",
            ],
        ),
        (
            Lang::Tr,
            "mode",
            "Çalışma şekli",
            "heat",
            &[
                "Otomatik",
                "Isıtma ve soğutma",
                "Isıtma",
                "Soğutma",
                "Nem alma",
                "Yalnızca fan",
                "Kapalı",
            ],
        ),
        (
            Lang::En,
            "programme",
            "Programme",
            "eco",
            &[
                "None",
                "Saving energy",
                "Away",
                "Full power",
                "Comfort",
                "At home",
                "Sleep",
                "By movement",
                "Ding-1",
            ],
        ),
        (
            Lang::De,
            "fan_speed",
            "Lüfterstufe",
            "Ding-2",
            &[
                "An",
                "Aus",
                "Automatisch",
                "Niedrig",
                "Mittel",
                "Hoch",
                "Ding-2",
            ],
        ),
    ] {
        let panel = panel(&state, lang)?;
        let labels = panel.all("label").into_iter();
        let mut labels = labels.filter(|one| one.get("for") == Some(id));
        assert_eq!(labels.next().map(Element::words).as_deref(), Some(label));
        let (options, now) = list(&panel, id)?;
        let says: Vec<&str> = options.iter().map(|(_, says)| &**says).collect();
        assert_eq!(says, words, "{lang:?}");
        assert_eq!(now.as_deref(), Some(chosen));
    }
    // One that has not said what it does.
    let mut state = state;
    state.state = "unknown".to_owned();
    let (options, now) = list(&panel(&state, Lang::En)?, "mode")?;
    assert_eq!((options.len(), now.as_deref()), (8, Some("")));
    assert_eq!(options[0], (String::new(), "Please choose".to_owned()));
    Ok(())
}

/// Next to how warm it is: whether it heats at this moment, if it says that.
#[test]
fn a_thermostat_says_what_it_does() -> TestResult {
    let theme = Theme::cave_home_default();
    let device = Entity::new("climate.a", "Ding", Domain::Climate, None::<String>);
    let status = |state: &EntityState, lang| -> Result<String, String> {
        let tile = html::fragment(&pages(&theme, lang).tile(&device, Some(state)))?;
        let status = tile.all_with_class("status");
        Ok(status.first().ok_or("it says nothing")?.words())
    };
    let doing = |action: &str| heater().with_string("hvac_action", action);
    for (state, says) in [
        (heater(), ["21° · On", "21° · An", "21° · Açık"]),
        (
            doing("heating"),
            [
                "21° · Heating now",
                "21° · Heizt gerade",
                "21° · Şu an ısıtıyor",
            ],
        ),
        (
            doing("preheating"),
            [
                "21° · Heating now",
                "21° · Heizt gerade",
                "21° · Şu an ısıtıyor",
            ],
        ),
        (
            doing("cooling"),
            [
                "21° · Cooling now",
                "21° · Kühlt gerade",
                "21° · Şu an soğutuyor",
            ],
        ),
        (
            doing("drying"),
            [
                "21° · Drying now",
                "21° · Entfeuchtet gerade",
                "21° · Şu an nem alıyor",
            ],
        ),
        (doing("idle"), ["21° · On", "21° · An", "21° · Açık"]),
        // Without a thermometer it still says the other half.
        (EntityState::on_off("cool"), ["On", "An", "Açık"]),
        (EntityState::on_off("off"), ["Off", "Aus", "Kapalı"]),
    ] {
        for (lang, says) in Lang::ALL.into_iter().zip(says) {
            assert_eq!(status(&state, lang)?, says, "{state:?}");
        }
    }
    Ok(())
}
