// SPDX-License-Identifier: Apache-2.0
//! What people come in by asks before it opens: a garage, a gate, a door, and
//! every lock. One press by mistake must not open the house.

use crate::html::{self, Element};
use crate::serving::style_sheet;
use crate::{FORM_TOKEN, States, TestResult, page_of, page_of_a_room, pages};
use cave_home_portal::area::{Area, Domain, Entity, Home};
use cave_home_portal::control::{A_LITTLE, Wish};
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
    let open = &["open"][..];
    let others = &["stop", "close"][..];
    // This one is there and would do nothing, so it does not ask either.
    let does_nothing = &["stop", "close", "open"][..];
    for (state, position, on_the_tile, on_its_page) in [
        ("closed", None, (nothing, open), (others, open)),
        ("closing", None, (nothing, open), (others, open)),
        ("unknown", None, (&["close"][..], open), (others, open)),
        // Perhaps it is open a little, and opens further.
        ("open", None, (&["close"], nothing), (others, open)),
        ("open", Some(40.0), (&["close"], nothing), (others, open)),
        (
            "open",
            Some(100.0),
            (&["close"], nothing),
            (does_nothing, nothing),
        ),
        (
            "opening",
            None,
            (&["close"], nothing),
            (does_nothing, nothing),
        ),
    ] {
        for class in ["door", "garage", "gate"] {
            let mut state = cover(state, class);
            if let Some(position) = position {
                state = state.with_number("position", position);
            }
            let both = |(at_once, asks): (&[&'static str], &[&'static str])| {
                (at_once.to_vec(), asks.to_vec())
            };
            let tile = tile(Domain::Cover, &state, Lang::En)?;
            assert_eq!(asked(&tile), both(on_the_tile), "{state:?}");
            let panel = panel(Domain::Cover, &state, Lang::En)?;
            assert_eq!(asked(&panel), both(on_its_page), "{state:?}");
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

/// Nobody is to read that a door is closed when it does not say so itself. Where it
/// is may be from before.
#[test]
fn a_door_is_closed_only_when_it_says_so() -> TestResult {
    for (state, position, of_a_door, of_a_blind) in [
        ("open", 0.0, "Open", "Closed"),
        ("unknown", 0.0, "Unknown", "Closed"),
        ("closed", 0.0, "Closed", "Closed"),
        ("closed", 40.0, "Open", "Open"),
        ("unknown", 40.0, "Open", "Open"),
    ] {
        let classes = [
            ("garage", of_a_door),
            ("hatch", of_a_door),
            ("blind", of_a_blind),
        ];
        for (class, says) in classes {
            let state = cover(state, class)
                .with_number("position", position)
                .with_number("supported_features", 15.0);
            for place in [
                tile(Domain::Cover, &state, Lang::En)?,
                panel(Domain::Cover, &state, Lang::En)?,
            ] {
                let status = place.all_with_class("status");
                let status = status.first().ok_or("no status")?;
                assert_eq!(status.words(), says, "{state:?}");
            }
            // It can be closed as long as it is not.
            let panel = panel(Domain::Cover, &state, Lang::En)?;
            let forms = panel.all("form").into_iter();
            let mut forms = forms.filter(|form| sent(form).get("action") == Some(&"close"));
            let button = forms.next().ok_or("nothing closes it")?.only("button")?;
            let is_done = button.get("aria-disabled").is_some();
            assert_eq!(is_done, says == "Closed", "{state:?}");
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
        let asks = vec!["open", "a_little"];
        assert_eq!(asked(&panel), (at_once, asks), "{state:?}");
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
            "Tor (Zimmer-A): kilit açılsın mı?",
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

/// Some actuators are made for blinds, and say of a garage as well that it has
/// slats. To turn them would open it, a little with each press and without a
/// question.
#[test]
fn a_door_has_no_slats() -> TestResult {
    let slats = ["open_slats", "stop_slats", "close_slats", "slats"];
    for (class, has_them) in [
        ("door", false),
        ("garage", false),
        ("gate", false),
        ("blind", true),
    ] {
        let state = cover("closed", class)
            .with_number("supported_features", 255.0)
            .with_number("position", 0.0)
            .with_number("tilt_position", 0.0);
        let panel = panel(Domain::Cover, &state, Lang::En)?;
        let forms = panel.all("form").into_iter();
        let words: Vec<_> = forms
            .filter_map(|form| sent(form).remove("action"))
            .collect();
        for word in slats {
            assert_eq!(words.contains(&word), has_them, "{class} {word}");
            let wish = Wish::read(Domain::Cover, &state, word, "50");
            assert_eq!(wish.is_some(), has_them, "{class} {word}");
        }
    }
    Ok(())
}

/// Far enough for the cat, and for nobody else. That is behind the question as
/// well, on the page of a door that can stop on its way.
#[test]
fn a_door_that_is_closed_can_be_opened_a_little() -> TestResult {
    let nearly = f64::from(A_LITTLE) - 1.0;
    for (state, features, position, has_it) in [
        ("closed", Some(15.0), Some(0.0), true),
        ("closed", Some(15.0), None, true),
        // It says where it is, so it can be told where to go.
        ("closed", None, Some(0.0), true),
        ("open", Some(15.0), Some(nearly), true),
        ("closing", Some(15.0), Some(nearly), true),
        // This would close it.
        ("open", Some(15.0), Some(f64::from(A_LITTLE)), false),
        ("open", Some(15.0), Some(40.0), false),
        // Nobody knows how far it is open.
        ("open", Some(15.0), None, false),
        ("unknown", Some(15.0), None, false),
        ("opening", Some(15.0), Some(nearly), false),
        // It goes all the way or not at all.
        ("closed", Some(11.0), Some(0.0), false),
        ("closed", Some(6.0), Some(0.0), false),
    ] {
        for class in ["door", "garage", "gate", "blind"] {
            let mut state = cover(state, class);
            for (name, number) in [("supported_features", features), ("position", position)] {
                if let Some(number) = number {
                    state = state.with_number(name, number);
                }
            }
            let has_it = has_it && class != "blind";
            let panel = panel(Domain::Cover, &state, Lang::En)?;
            let (_, behind) = asked(&panel);
            assert_eq!(behind.contains(&"a_little"), has_it, "{state:?}");
            assert_eq!(behind.last() == Some(&"a_little"), has_it, "{state:?}");
            let wish = Wish::read(Domain::Cover, &state, "a_little", "");
            assert_eq!(wish, has_it.then_some(Wish::ALittle), "{state:?}");
            // The tile is for what people do most.
            let tile = tile(Domain::Cover, &state, Lang::En)?;
            assert!(!asked(&tile).1.contains(&"a_little"));
        }
    }
    let state = cover("closed", "garage").with_number("supported_features", 15.0);
    for (lang, says) in Lang::ALL
        .into_iter()
        .zip(["Open a little", "Etwas öffnen", "Biraz aç"])
    {
        let panel = panel(Domain::Cover, &state, lang)?;
        let question = panel.only("details")?;
        let answers = question.all("form");
        let words: Vec<String> = answers.iter().map(|form| form.words()).collect();
        assert_eq!(words.len(), 2, "{words:?}");
        assert_eq!(words[1], says);
        // It is an answer, and the door takes its time for it.
        assert_eq!(sent(answers[1]).get("sure"), Some(&"yes"));
        assert!(answers[1].get("data-moves").is_some());
    }
    Ok(())
}

/// A gate that has nothing but "open" has no empty line above the question.
#[test]
fn a_gate_that_only_opens_has_the_question_alone() -> TestResult {
    let state = cover("closed", "gate").with_number("supported_features", 1.0);
    let panel = panel(Domain::Cover, &state, Lang::En)?;
    assert_eq!(asked(&panel), (vec![], vec!["open"]));
    assert_eq!(panel.all_with_class("moves").len(), 0);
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
    // In a line of its own, and at the top of that tile: the one next to it may be
    // taller, and the button is not to move when the question opens.
    for rule in [
        "\n.tile[data-door] form,\n.tile .ask {\n  flex: 1 0 100%;\n}",
        "\n.tile[data-door] {\n  align-content: flex-start;\n}",
    ] {
        assert!(style_sheet()?.contains(rule), "{rule}");
    }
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
