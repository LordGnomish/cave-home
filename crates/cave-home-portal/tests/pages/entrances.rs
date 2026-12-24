// SPDX-License-Identifier: Apache-2.0
//! What people come in by asks before it opens: a garage, a gate, a door, and
//! every lock. One press by mistake must not open the house.

use crate::html::{self, Element};
use crate::serving::style_sheet;
use crate::{FORM_TOKEN, States, TestResult, page_of, page_of_a_room, pages};
use cave_home_portal::area::{Area, Domain, Entity, Home};
use cave_home_portal::label::{Lang, Phrase};
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::EntityState;
use std::collections::HashMap;

/// A cover of this class.
fn cover(state: &str, class: &str) -> EntityState {
    EntityState::on_off(state).with_string("device_class", class)
}

/// A door in the hall, with the name of that room as the server gives it.
fn door(id: &str, domain: Domain) -> Entity {
    let mut door = Entity::new(id, "Tor", domain, Some("hall"));
    door.area_name = Some("Zimmer-A".to_owned());
    door
}

fn tile(domain: Domain, state: &EntityState, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::fragment(&pages(&theme, lang).tile(&door("x.door", domain), Some(state)))
}

fn panel(domain: Domain, state: &EntityState, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    let door = door("x.door", domain);
    html::fragment(&pages(&theme, lang).panel(&door, Some(state), None))
}

/// What `form` sends.
fn sent(form: &Element) -> HashMap<&str, &str> {
    let fields = form.all("input").into_iter();
    fields
        .filter_map(|one| Some((one.get("name")?, one.get("value")?)))
        .collect()
}

/// What the forms in `place` ask for: first those that are sent at once, then
/// those behind a question. That is the order on the page as well: no button
/// moves away under a finger when a question opens.
fn asked(place: &Element) -> (Vec<&str>, Vec<&str>) {
    let questions = place.all("details").into_iter();
    let behind: usize = questions.map(|one| one.all("form").len()).sum();
    let forms = place.all("form").into_iter();
    let mut words: Vec<_> = forms
        .filter_map(|form| sent(form).get("action").copied())
        .collect();
    let last = words.split_off(words.len() - behind);
    (words, last)
}

/// To close, to lock and to stop is always one press.
#[test]
fn what_people_come_in_by_asks_before_it_opens() -> TestResult {
    let nothing: &[&str] = &[];
    for (state, on_the_tile, on_its_page) in [
        ("closed", (nothing, &["open"][..]), &["stop", "close"][..]),
        ("closing", (nothing, &["open"]), &["stop", "close"]),
        ("unknown", (&["close"], &["open"]), &["stop", "close"]),
        // The last one is there and would do nothing.
        ("open", (&["close"], nothing), &["stop", "close", "open"]),
        ("opening", (&["close"], nothing), &["stop", "close", "open"]),
    ] {
        for class in ["door", "garage", "gate"] {
            let state = cover(state, class);
            let (at_once, asks) = on_the_tile;
            let expected = (at_once.to_vec(), asks.to_vec());
            assert_eq!(asked(&tile(Domain::Cover, &state, Lang::En)?), expected);
            let expected = (on_its_page.to_vec(), asks.to_vec());
            assert_eq!(asked(&panel(Domain::Cover, &state, Lang::En)?), expected);
        }
    }
    // Nobody comes in by these.
    let others = [
        "awning", "blind", "curtain", "damper", "shade", "shutter", "window",
    ];
    for state in &others.map(|class| cover("closed", class)) {
        let tile = tile(Domain::Cover, state, Lang::En)?;
        assert_eq!(asked(&tile), (vec!["open"], vec![]), "{state:?}");
        let panel = panel(Domain::Cover, state, Lang::En)?;
        let all = vec!["open", "stop", "close"];
        assert_eq!(asked(&panel), (all, vec![]), "{state:?}");
    }
    for (state, at_once, asks) in [
        ("locked", nothing, &["unlock"][..]),
        ("unlocked", &["lock"], nothing),
        ("jammed", &["lock"], &["unlock"]),
        ("open", &["lock"], &["unlock"]),
        ("unknown", &["lock"], &["unlock"]),
    ] {
        let expected = (at_once.to_vec(), asks.to_vec());
        let state = EntityState::on_off(state);
        for place in [
            tile(Domain::Lock, &state, Lang::En)?,
            panel(Domain::Lock, &state, Lang::En)?,
        ] {
            assert_eq!(asked(&place), expected, "{state:?}");
        }
    }
    Ok(())
}

/// A garage door on a relay often says nothing. It is not to open with one press
/// because of that, and neither is one with a word that nobody knows.
#[test]
fn what_has_not_said_what_it_is_asks_as_well() -> TestResult {
    for state in [EntityState::on_off("closed"), cover("closed", "hatch")] {
        let state = state
            .with_number("position", 0.0)
            .with_number("supported_features", 15.0);
        let tile = tile(Domain::Cover, &state, Lang::En)?;
        assert_eq!(asked(&tile), (vec![], vec!["open"]), "{state:?}");
        assert_eq!(tile.get("data-door"), Some("yes"), "{state:?}");
        let panel = panel(Domain::Cover, &state, Lang::En)?;
        // Without a slider, which would open it without a question.
        let at_once = vec!["stop", "close"];
        assert_eq!(asked(&panel), (at_once, vec!["open"]), "{state:?}");
    }
    Ok(())
}

/// A scene is one large button, and it asks if it opens what people come in by.
#[test]
fn a_scene_that_opens_a_door_asks_with_the_names_of_the_doors() -> TestResult {
    let opens = EntityState::on_off("unknown").with_list("opens", ["Garage", "Tür"]);
    for (lang, asks, yes) in [
        (Lang::En, "This also opens Garage, Tür. Run it?", "Yes, run"),
        (
            Lang::De,
            "Das öffnet auch Garage, Tür. Starten?",
            "Ja, starten",
        ),
        (
            Lang::Tr,
            "Bu şunları da açar: Garage, Tür. Başlatılsın mı?",
            "Evet, başlat",
        ),
    ] {
        for place in [
            tile(Domain::Scene, &opens, lang)?,
            panel(Domain::Scene, &opens, lang)?,
        ] {
            assert_eq!(asked(&place), (vec![], vec!["run"]), "{lang:?}");
            let question = place.only("details")?;
            assert_eq!(question.only("p")?.words(), asks);
            assert_eq!(question.only("p")?.all("bdi").len(), 2);
            let form = question.only("form")?;
            assert_eq!(form.only("button")?.words(), yes);
            assert_eq!(sent(form).get("sure"), Some(&"yes"));
        }
    }
    let plain = EntityState::on_off("unknown");
    let tile = tile(Domain::Scene, &plain, Lang::En)?;
    assert_eq!(asked(&tile), (vec!["run"], vec![]));
    assert!(tile.has_class("scene"));
    Ok(())
}

/// One sentence with the name of the thing and its room, and one answer. Whoever
/// does not want that presses the first button again, or goes on.
#[test]
fn the_question_names_the_door_and_its_room() -> TestResult {
    let (garage, lock) = (cover("closed", "garage"), EntityState::on_off("locked"));
    let (opens, unlocks) = (Phrase::ActionOpen, Phrase::ActionUnlock);
    for (lang, says, asks, yes) in [
        (Lang::En, opens, "Open Tor (Zimmer-A)?", "Yes, open"),
        (Lang::De, opens, "Tor (Zimmer-A) öffnen?", "Ja, öffnen"),
        (Lang::Tr, opens, "Tor (Zimmer-A) açılsın mı?", "Evet, aç"),
        (Lang::En, unlocks, "Unlock Tor (Zimmer-A)?", "Yes, unlock"),
        (
            Lang::De,
            unlocks,
            "Tor (Zimmer-A) entriegeln?",
            "Ja, entriegeln",
        ),
        (
            Lang::Tr,
            unlocks,
            "Tor (Zimmer-A) kilidi açılsın mı?",
            "Evet, kilidi aç",
        ),
    ] {
        let (domain, state, word) = match says {
            Phrase::ActionOpen => (Domain::Cover, &garage, "open"),
            _ => (Domain::Lock, &lock, "unlock"),
        };
        for place in [tile(domain, state, lang)?, panel(domain, state, lang)?] {
            let question = place.only("details")?;
            assert_eq!(question.get("open"), None);
            let button = question.only("summary")?.words();
            assert!(button.starts_with(says.text(lang)), "{button}");
            let sentence = question.only("p")?;
            assert_eq!(sentence.words(), asks);
            // Neither name turns the sentence around it.
            assert_eq!(sentence.all("bdi").len(), 2);
            let form = question.only("form")?;
            assert_eq!(form.only("button")?.words(), yes);
            assert_eq!(form.get("method"), Some("post"));
            let expected = [
                ("entity", "x.door"),
                ("action", word),
                ("sure", "yes"),
                ("token", FORM_TOKEN),
            ];
            assert_eq!(sent(form), HashMap::from(expected));
        }
    }
    // One in no room has its name alone.
    let theme = Theme::cave_home_default();
    let alone = Entity::new("x.door", "Tor", Domain::Lock, None::<String>);
    let tile = html::fragment(&pages(&theme, Lang::En).tile(&alone, Some(&lock)))?;
    let question = tile.only("details")?;
    assert_eq!(question.only("p")?.words(), "Unlock Tor?");
    Ok(())
}

/// A finger that only wants to scroll would open it on the way, and so would the
/// buttons next to the slider. The page says how far it is open, and has the
/// other buttons.
#[test]
fn a_door_has_no_slider() -> TestResult {
    for (class, has_one) in [("garage", 0), ("gate", 0), ("door", 0), ("blind", 1)] {
        let state = cover("open", class)
            .with_number("position", 40.0)
            .with_number("supported_features", 15.0);
        let panel = panel(Domain::Cover, &state, Lang::En)?;
        let fields = panel.all("input").into_iter();
        let sliders = fields.filter(|one| one.get("type") == Some("range"));
        assert_eq!(sliders.count(), has_one, "{class}");
        let facts = panel.all_with_class("facts");
        let facts: Vec<String> = facts.iter().map(|one| one.words()).collect();
        assert_eq!(facts, ["40%"], "{class}");
    }
    Ok(())
}

/// Its button has a line of its own, open or closed, so it is where it was when
/// the question opens below it: a second tap does not come down on the answer.
#[test]
fn the_button_of_a_door_stays_where_it_is() -> TestResult {
    let marked = |tile: &Element| tile.get("data-door") == Some("yes");
    for state in ["closed", "opening", "open", "closing", "unknown"] {
        let garage = cover(state, "garage");
        assert!(marked(&tile(Domain::Cover, &garage, Lang::En)?), "{state}");
        let blind = cover(state, "blind");
        assert!(!marked(&tile(Domain::Cover, &blind, Lang::En)?), "{state}");
    }
    let locked = EntityState::on_off("locked");
    assert!(marked(&tile(Domain::Lock, &locked, Lang::En)?));
    let rule = "\n.tile[data-door] form,\n.tile .ask {\n  flex: 1 0 100%;\n}";
    assert!(style_sheet()?.contains(rule));
    Ok(())
}

/// The home and a room have the question of each door.
#[test]
fn every_page_with_a_door_asks() -> TestResult {
    let mut home = Home::new();
    home.add_area(Area::new("hall", "Zimmer-A", "door"));
    home.add_entity(door("cover.a", Domain::Cover));
    home.add_entity(door("lock.a", Domain::Lock));
    let mut states = States::new();
    states.insert("cover.a".to_owned(), cover("closed", "garage"));
    states.insert("lock.a".to_owned(), EntityState::on_off("locked"));
    for page in [
        page_of(&home, &states, Lang::En)?,
        page_of_a_room(&home, &states, "hall", Lang::En)?,
    ] {
        let sentences = page.all_with_class("ask").into_iter();
        let sentences: Vec<String> = sentences
            .map(|ask| ask.only("p").map(Element::words))
            .collect::<Result<_, _>>()?;
        for expected in ["Open Tor (Zimmer-A)?", "Unlock Tor (Zimmer-A)?"] {
            assert!(sentences.iter().any(|one| one == expected), "{sentences:?}");
        }
    }
    Ok(())
}
