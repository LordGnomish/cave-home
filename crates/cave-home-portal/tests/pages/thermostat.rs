// SPDX-License-Identifier: Apache-2.0
//! The page of a thermostat: how warm it is, how warm it is to be, and two large
//! buttons for half a degree.

use crate::html::{self, Element};
use crate::{TestResult, pages};
use cave_home_portal::area::{Domain, Entity};
use cave_home_portal::control::Wish;
use cave_home_portal::label::Lang;
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::EntityState;
use cave_home_portal::warmth::Warm;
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
        // It was set at the device, below what it lets others set,
        (5.0, None, None, [end("5"), further("7")]),
        // and above that.
        (25.0, None, Some((16.0, 24.0)), [further("24"), end("25")]),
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

/// Two temperatures have two buttons each. Whoever hears one of them hears for
/// which it is, after the word that everybody sees.
#[test]
fn the_buttons_of_two_temperatures_have_names_of_their_own() -> TestResult {
    let state = EntityState::on_off("heat_cool")
        .with_number("supported_features", TWO_TEMPERATURES)
        .with_number("target_temp_low", 19.0)
        .with_number("target_temp_high", 24.5);
    for (lang, names) in [
        (
            Lang::En,
            [
                "Colder: Not colder than",
                "Warmer: Not colder than",
                "Colder: Not warmer than",
                "Warmer: Not warmer than",
            ],
        ),
        (
            Lang::De,
            [
                "Kälter: Nicht kälter als",
                "Wärmer: Nicht kälter als",
                "Kälter: Nicht wärmer als",
                "Wärmer: Nicht wärmer als",
            ],
        ),
        (
            Lang::Tr,
            [
                "Daha soğuk: En az",
                "Daha sıcak: En az",
                "Daha soğuk: En çok",
                "Daha sıcak: En çok",
            ],
        ),
    ] {
        let panel = panel(&state, lang)?;
        let steps = panel.all_with_class("step");
        let found: Vec<String> = steps.iter().map(|one| one.words()).collect();
        assert_eq!(found, names);
        for (step, name) in steps.iter().zip(names) {
            let unseen = step.all_with_class("unseen");
            let unseen = unseen.first().ok_or("nothing for the ear")?.words();
            let seen = name.split(':').next().unwrap_or_default();
            assert_eq!(format!("{seen}{unseen}"), name);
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

/// The home takes a temperature the way the page writes it, and only one that
/// the thermostat can have.
#[test]
fn a_form_sets_what_the_thermostat_takes() -> TestResult {
    let state = heater()
        .with_number("min_temp", 16.0)
        .with_number("max_temp", 30.0);
    let read = |value: &str| match Wish::read(Domain::Climate, &state, "temperature", value) {
        Some(Wish::Warmth(Warm::To(degrees))) => Ok(Some(degrees.to_string())),
        None => Ok(None),
        other => Err(format!("{value:?}: {other:?}")),
    };
    for value in ["16", "21.5", "21.25", "30"] {
        assert_eq!(read(value)?.as_deref(), Some(value));
    }
    for value in ["15.99", "30.01", "-20", "1e9"] {
        assert_eq!(read(value)?, None, "{value:?}");
    }
    for value in [
        "", "21,5", "21.50", "+21.5", " 21.5", "021.5", "2.15e1", "21.456", "NaN",
    ] {
        assert_eq!(read(value)?, None, "{value:?}");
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
    // Whoever sets both in a row sets both: each form has the other one as well,
    // and the script knows where that is by now.
    for form in panel.all("form") {
        let field = |name: &str| {
            let mut fields = form.all("input").into_iter();
            fields.find(|one| one.get("name") == Some(name))
        };
        let word = field("action").and_then(|one| one.get("value"));
        let expected = match word {
            Some("low") => ("24.5", "high"),
            Some("high") => ("19", "low"),
            _ => return Err(format!("a form for {word:?}").into()),
        };
        let other = field("other").ok_or("nothing about the other one")?;
        assert_eq!(other.get("type"), Some("hidden"));
        let says = (other.get("value"), other.get("data-of"));
        assert_eq!(says, (Some(expected.0), Some(expected.1)));
        assert!(panel.by_id(expected.1).is_some());
    }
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

/// Home Assistant, core, `components/climate/const.py`.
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
        // It says between which two it stays, and not that it takes others.
        (
            all(0.0)
                .with_number("target_temp_low", 19.0)
                .with_number("target_temp_high", 24.0),
            &["mode"],
        ),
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

/// What the list `id` has: its label, and of each choice the value and the words,
/// with a `*` in front of the one that is chosen.
fn list(panel: &Element, id: &str) -> Result<Vec<String>, String> {
    let list = panel.by_id(id).ok_or_else(|| format!("no {id}"))?;
    let labels = panel.all("label").into_iter();
    let label = labels.filter(|one| one.get("for") == Some(id));
    let options = list.all("option").into_iter().map(|one| {
        let chosen = one.get("selected").map_or("", |_| "*");
        let value = one.get("value").unwrap_or_default();
        format!("{chosen}{value}: {}", one.words())
    });
    Ok(label.map(Element::words).chain(options).collect())
}

/// One that has everything Home Assistant has a word for, and a name of its own
/// in each list. "eco" is no mode there.
fn everything() -> EntityState {
    let mut state = heater();
    state
        .numbers
        .retain(|(name, _)| name != "supported_features");
    let modes = "off heat cool heat_cool auto dry fan_only eco";
    let presets = "none eco away boost comfort home sleep activity Ding-1";
    let speeds = "on off auto low medium high Ding-2";
    state
        .with_number("supported_features", ONE_TEMPERATURE + PRESET + FAN)
        .with_list("hvac_modes", modes.split(' '))
        .with_list("preset_modes", presets.split(' '))
        .with_list("fan_modes", speeds.split(' '))
        .with_string("preset_mode", "eco")
        .with_string("fan_mode", "Ding-2")
}

/// The words of Home Assistant are for programs. What a device calls by another
/// name keeps that.
#[test]
fn a_list_of_a_thermostat_is_in_the_words_of_the_home() -> TestResult {
    let expected = [
        (
            Lang::En,
            "mode",
            "Mode; auto: Automatic; heat_cool: Heating and cooling; *heat: Heating; \
             cool: Cooling; dry: Drying; fan_only: Fan only; off: Off",
        ),
        (
            Lang::De,
            "mode",
            "Betriebsart; auto: Automatisch; heat_cool: Heizen und kühlen; *heat: Heizen; \
             cool: Kühlen; dry: Entfeuchten; fan_only: Nur Lüfter; off: Aus",
        ),
        (
            Lang::Tr,
            "mode",
            "Çalışma şekli; auto: Otomatik; heat_cool: Isıtma ve soğutma; *heat: Isıtma; \
             cool: Soğutma; dry: Nem alma; fan_only: Yalnızca fan; off: Kapalı",
        ),
        (
            Lang::En,
            "programme",
            "Programme; none: None; *eco: Saving energy; away: Away; boost: Full power; \
             comfort: Comfort; home: At home; sleep: Sleep; activity: By movement; Ding-1: Ding-1",
        ),
        (
            Lang::De,
            "fan_speed",
            "Lüfterstufe; on: An; off: Aus; auto: Automatisch; low: Niedrig; medium: Mittel; \
             high: Hoch; *Ding-2: Ding-2",
        ),
    ];
    for (lang, id, expected) in expected {
        let panel = panel(&everything(), lang)?;
        assert_eq!(list(&panel, id)?.join("; "), expected);
    }
    Ok(())
}

#[test]
fn a_list_says_when_nobody_knows_what_is_chosen() -> TestResult {
    let mut state = everything();
    state.state = "unknown".to_owned();
    state.strings.clear();
    for (id, count) in [("mode", 7), ("programme", 9), ("fan_speed", 7)] {
        let list = list(&panel(&state, Lang::En)?, id)?;
        assert_eq!(list.len(), 2 + count, "{list:?}");
        assert_eq!(list[1], "*: Please choose");
    }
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
