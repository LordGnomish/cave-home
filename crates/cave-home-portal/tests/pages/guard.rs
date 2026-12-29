// SPDX-License-Identifier: Apache-2.0
//! The alarm of the house: above the rooms, and with one field for its code.

use crate::html::{self, Element, Node};
use crate::serving::{script, style_sheet};
use crate::{FORM_TOKEN, States, TestResult, alarm_with, house_alarm, page_of, pages};
use cave_home_portal::area::{Area, Domain, Entity, Home};
use cave_home_portal::control::Wish;
use cave_home_portal::label::Lang;
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::{ActionKind, EntityState, tile};

fn alarm(area: Option<&str>) -> Entity {
    Entity::new("alarm_control_panel.a", "Ding", Domain::Alarm, area)
}

fn panel(state: &EntityState, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::fragment(&pages(&theme, lang).panel(&alarm(None), Some(state), None))
}

/// What the buttons of the form ask for.
fn ways(panel: &Element) -> Result<Vec<&str>, String> {
    let form = panel.only("form")?;
    let buttons = form.all("button").into_iter();
    let buttons = buttons.filter(|button| button.get("name") == Some("action"));
    Ok(buttons.filter_map(|button| button.get("value")).collect())
}

#[test]
fn it_says_what_it_is_and_never_that_it_is_off_if_nobody_knows() {
    let says = |state: &str, lang| {
        let tile = tile(&alarm(None), &EntityState::on_off(state), lang);
        (tile.status, tile.active)
    };
    for (state, status, is_on) in [
        ("disarmed", "Alarm is off", false),
        ("armed_away", "Alarm is on: nobody is at home", true),
        ("armed_home", "Alarm is on: somebody is at home", true),
        ("armed_night", "Alarm is on for the night", true),
        ("arming", "Alarm goes on: time to leave", true),
        ("disarming", "Alarm is being turned off", true),
        ("pending", "Alarm is about to sound: turn it off now", true),
        ("triggered", "The alarm sounds. Check the house.", true),
        ("unknown", "Unknown", false),
        ("", "Unknown", false),
        ("singing", "Unknown", true),
    ] {
        assert_eq!(says(state, Lang::En), (status.to_owned(), is_on), "{state}");
    }
    assert_eq!(
        says("triggered", Lang::Tr).0,
        "Alarm çalıyor. Evi kontrol et."
    );
}

/// Its state is what somebody wants to see first, whatever else there is.
#[test]
fn it_stands_above_the_rooms() -> TestResult {
    let mut home = Home::new();
    home.add_area(Area::new("hall", "Hall", "door"));
    home.add_entity(Entity::new("light.a", "Lamp", Domain::Light, Some("hall")));
    home.add_entity(Entity::new(
        "switch.b",
        "Plug",
        Domain::Switch,
        None::<String>,
    ));
    let mut states = States::new();
    states.insert("light.a".to_owned(), EntityState::on_off("on"));
    states.insert("switch.b".to_owned(), EntityState::on_off("on"));
    states.insert(
        "alarm_control_panel.a".to_owned(),
        house_alarm("armed_away"),
    );
    for (area, times) in [(None, 1), (Some("hall"), 2)] {
        let mut home = home.clone();
        home.add_entity(alarm(area));
        let page = page_of(&home, &states, Lang::En)?;
        let headings: Vec<String> = page.all("h2").iter().map(|one| one.words()).collect();
        assert_eq!(headings[0], "The alarm of the house", "{headings:?}");
        let places = page.everything().into_iter();
        let places = places.filter(|one| one.get("data-entity") == Some("alarm_control_panel.a"));
        let places: Vec<_> = places.collect();
        assert_eq!(places.len(), times, "{area:?}");
        // A tile has no room for a code. It leads to the page that has one.
        assert_eq!(places[0].all("form"), [] as [&Element; 0]);
        let link = places[0].only("a")?.get("href");
        assert_eq!(link, Some("/device/alarm_control_panel.a"));
    }
    Ok(())
}

#[test]
fn it_is_turned_on_in_the_ways_it_has_and_off() -> TestResult {
    let all = [
        "arm_away",
        "arm_home",
        "arm_night",
        "arm_vacation",
        "arm_custom",
    ];
    assert_eq!(ways(&panel(&house_alarm("disarmed"), Lang::En)?)?, all);
    let two = alarm_with("disarmed", 6.0, "number", &[]);
    assert_eq!(ways(&panel(&two, Lang::En)?)?, ["arm_away", "arm_night"]);
    for state in ["arming", "disarming", "armed_home", "pending", "triggered"] {
        let panel = panel(&house_alarm(state), Lang::En)?;
        assert_eq!(ways(&panel)?, ["disarm"], "{state}");
        let is_loud = panel
            .everything()
            .iter()
            .any(|one| one.get("data-loud").is_some());
        assert_eq!(
            is_loud,
            ["pending", "triggered"].contains(&state),
            "{state}"
        );
    }
    // The key "Enter" presses the first one. Nobody turns on by that what may be on.
    let unknown = panel(&house_alarm("unknown"), Lang::En)?;
    let unknown = ways(&unknown)?;
    assert_eq!((unknown[0], &unknown[1..]), ("disarm", &all[..]));
    Ok(())
}

/// The code is typed once, whatever is wanted then.
#[test]
fn there_is_one_field_for_the_code_and_large_keys() -> TestResult {
    let whole = panel(&house_alarm("disarmed"), Lang::En)?;
    let form = whole.only("form")?;
    assert_eq!(
        form.get("action"),
        Some("/device/alarm_control_panel.a#here")
    );
    assert_eq!(form.get("data-waits"), Some("yes"));
    let inputs = form.all("input");
    let value = |name: &str| inputs.iter().find(|one| one.get("name") == Some(name));
    let token = value("token").and_then(|one| one.get("value"));
    assert_eq!(token, Some(FORM_TOKEN));
    // The button says what is wanted, and nothing else does.
    assert_eq!(value("action"), None);
    let field = value("code").ok_or("no field")?;
    for (attribute, expected) in [
        ("type", Some("text")),
        ("autocomplete", Some("off")),
        ("inputmode", Some("numeric")),
        ("required", Some("")),
        ("value", None),
    ] {
        assert_eq!(field.get(attribute), expected, "{attribute}");
    }
    let keys = form.all("button").into_iter();
    let keys: Vec<_> = keys.filter(|key| key.get("data-key").is_some()).collect();
    let digits: Vec<_> = keys.iter().filter_map(|key| key.get("data-key")).collect();
    assert_eq!(
        digits,
        ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-"]
    );
    // None of them sends anything.
    assert!(keys.iter().all(|key| key.get("type") == Some("button")));
    // They would do nothing without the script, and so nobody sees them then.
    let sheet = style_sheet()?;
    let (hidden, shown) = (
        ".guard .keys {\n  display: none;",
        "[data-script=\"runs\"] .guard .keys",
    );
    assert!(sheet.contains(hidden) && sheet.contains(shown));
    assert!(script()?.contains("[data-key]"));
    // After wrong codes the alarm takes its time. The page waits for its answer, and
    // does not say meanwhile that it has done nothing.
    let waits = "form.dataset.waits || form.dataset.moves ? onTheWay : inTime";
    assert_eq!(script()?.matches(waits).count(), 2);
    for rule in [
        // The button says what for, and a key writes into the field.
        "if (pressed && pressed.form === form) data.set(\"action\", pressed.value);",
        "field.value = key === \"-\" ? field.value.slice(0, -1) : field.value + key;",
        // A window that somebody closes is a sentence less above the keys, and they are a
        // row higher then: what a finger meets now is not what it was meant for.
        "if (stood && keys() !== stood) moved = performance.now();",
        "if (performance.now() - moved < 500) return;",
    ] {
        assert_eq!(script()?.matches(rule).count(), 1, "{rule}");
    }

    // A word is typed on other keys, and without a code there is no field.
    let word = alarm_with("disarmed", 2.0, "text", &[]);
    let word = panel(&word, Lang::En)?;
    assert!(
        !word
            .everything()
            .iter()
            .any(|one| one.get("data-key").is_some())
    );
    assert_eq!(word.only("form")?.all("input").len(), 3);
    let free = EntityState::on_off("disarmed").with_number("supported_features", 2.0);
    let free = panel(&free, Lang::En)?;
    assert_eq!(free.only("form")?.all("input").len(), 2);
    Ok(())
}

/// Turning it on may need no code, and turning it off does.
#[test]
fn a_form_is_read_as_the_page_offers_it() {
    let state = |state: &str| {
        EntityState::on_off(state)
            .with_number("supported_features", 2.0)
            .with_string("code_format", "number")
    };
    let read = |state: &EntityState, word| Wish::read(Domain::Alarm, state, word, "");
    let off = state("disarmed");
    let away = |needs| Some(Wish::Alarm(ActionKind::ArmAway, needs));
    assert_eq!(read(&off, "arm_away"), away(false));
    let strict = off.clone().with_string("code_arm_required", "yes");
    assert_eq!(read(&strict, "arm_away"), away(true));
    for word in ["arm_home", "disarm", "unlock", ""] {
        assert_eq!(read(&off, word), None, "{word}");
    }
    let disarm = Some(Wish::Alarm(ActionKind::Disarm, true));
    assert_eq!(read(&state("triggered"), "disarm"), disarm);
    assert_eq!(read(&state("unavailable"), "disarm"), None);
}

#[test]
fn whatever_is_still_open_is_a_sentence() -> TestResult {
    for (lang, sentence) in [
        (Lang::En, "Ding-11 is still open."),
        (Lang::De, "Ding-11 ist noch offen."),
        (Lang::Tr, "Ding-11 hâlâ açık."),
    ] {
        let says = panel(&house_alarm("disarmed"), lang)?.words();
        assert!(says.contains(sentence), "{says}");
        assert!(says.contains("Ding-12"), "{says}");
        // It can be turned on all the same.
        assert_eq!(ways(&panel(&house_alarm("disarmed"), lang)?)?.len(), 5);
    }
    // Whoever has to turn it off has no time for that.
    for state in ["armed_away", "pending", "triggered"] {
        let says = panel(&house_alarm(state), Lang::En)?.words();
        assert!(!says.contains("open"), "{state}: {says}");
    }
    let closed = alarm_with("disarmed", 63.0, "number", &[]);
    let closed = panel(&closed, Lang::En)?;
    assert!(!closed.words().contains("open"));
    // The script puts a new part where the old one was, by number. If the form
    // moved, whoever is typing would begin again.
    let form_is = |panel: &Element| {
        let is_the_form = |one: &Node| matches!(one, Node::Element(one) if one.name == "form");
        panel.children.iter().position(is_the_form)
    };
    assert_eq!(
        form_is(&closed),
        form_is(&panel(&house_alarm("disarmed"), Lang::En)?)
    );
    Ok(())
}
