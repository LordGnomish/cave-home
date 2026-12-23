// SPDX-License-Identifier: Apache-2.0
//! The page of a room, and the buttons for everything of one kind at once.

use crate::html::{self, Element};
use crate::serving::script;
use crate::{FORM_TOKEN, States, TestResult, furnished, page_of, page_of_a_room, pages};
use cave_home_portal::area::{Area, Domain, Entity, Home};
use cave_home_portal::label::Lang;
use cave_home_portal::page::RoomView;
use cave_home_portal::serving::{self, field};
use cave_home_portal::theme::Theme;
use cave_home_portal::together::{Together, is_blind};
use cave_home_portal::viewmodel::EntityState;
use cave_home_portal::words;

/// The value of the hidden field `name` in a form.
fn hidden<'a>(form: &'a Element, name: &str) -> Option<&'a str> {
    let inputs = form.all("input").into_iter();
    let mut inputs = inputs.filter(|one| one.get("type") == Some("hidden"));
    inputs
        .find(|one| one.get("name") == Some(name))?
        .get("value")
}

/// The forms that are for everything of one kind, with their words.
fn for_all(page: &Element) -> Vec<(Together, &Element)> {
    let forms = page.all("form").into_iter();
    forms
        .filter_map(|form| Some((Together::from_word(hidden(form, field::ACTION)?)?, form)))
        .collect()
}

/// A cover that can be closed, of a class of Home Assistant or of none.
fn cover(class: Option<&str>) -> EntityState {
    let cover = EntityState::on_off("open").with_number("supported_features", 3.0);
    match class {
        Some(class) => cover.with_string("device_class", class),
        None => cover,
    }
}

/// A home with one room, and so many lights, blinds and garage doors in it.
fn home_with(lights: usize, blinds: usize, doors: usize) -> (Home, States) {
    let mut home = Home::new();
    home.add_area(Area::new("a", "Zimmer-A", "sofa"));
    let mut states = States::new();
    let kinds = [
        ("light", Domain::Light, lights, EntityState::on_off("off")),
        ("cover", Domain::Cover, blinds, cover(Some("shutter"))),
        ("cover", Domain::Cover, doors, cover(Some("garage"))),
    ];
    let mut number = 0;
    for (kind, domain, count, state) in kinds {
        for _ in 0..count {
            number += 1;
            let id = format!("{kind}.{number}");
            let name = format!("Ding-{number}");
            home.add_entity(Entity::new(&*id, name, domain, Some("a")));
            states.insert(id, state.clone());
        }
    }
    (home, states)
}

#[test]
fn a_room_has_a_page_with_everything_in_it() -> TestResult {
    let (home, states) = furnished();
    for lang in Lang::ALL {
        let page = page_of_a_room(&home, &states, "living", lang)?;
        let brand = Theme::default_in(lang).brand;
        assert_eq!(page.only("h1")?.words(), "Zimmer-A");
        assert_eq!(page.only("title")?.words(), format!("Zimmer-A – {brand}"));
        let back = page.only("header")?.only("a")?;
        assert_eq!(back.get("href"), Some(serving::HOME));
        assert_eq!(back.words(), brand);
        // The scene of the room is there as well, and nothing of another room.
        let places: Vec<_> = page.all("li").iter().map(|li| li.get("id")).collect();
        assert_eq!(
            places,
            [
                "light.a", "light.b", "switch.a", "lock.a", "lock.b", "cover.a", "scene.a"
            ]
            .map(|id| format!("devices-{id}"))
            .each_ref()
            .map(|id| Some(id.as_str()))
        );
        for place in page.all("li") {
            let form = place.only("form")?;
            let back = format!("/room/living#{}", place.get("id").unwrap_or_default());
            assert_eq!(form.get("action"), Some(&*back));
        }
        let body = page.only("body")?;
        assert_eq!(body.get("data-events"), Some("/events?page=/room/living"));
    }
    Ok(())
}

/// A screen reader goes from heading to heading, and no step is left out.
#[test]
fn the_headings_of_a_room_are_its_name_and_its_devices() -> TestResult {
    let (home, states) = furnished();
    let page = page_of_a_room(&home, &states, "bed", Lang::De)?;
    let headings: Vec<(&str, String)> = page
        .everything()
        .into_iter()
        .filter(|one| ["h1", "h2", "h3"].contains(&&*one.name))
        .map(|one| (&*one.name, one.words()))
        .collect();
    assert_eq!(headings[0], ("h1", "Zimmer-B".to_owned()));
    let devices = words::DEVICES.text(Lang::De);
    assert_eq!(headings[1], ("h2", devices.to_owned()));
    assert!(headings[2..].iter().all(|(name, _)| *name == "h3"));
    // The page says it to a screen reader only.
    assert!(page.only("h2")?.has_class("unseen"));
    Ok(())
}

#[test]
fn a_room_with_nothing_in_it_says_how_that_changes() -> TestResult {
    let (home, states) = furnished();
    for lang in Lang::ALL {
        let page = page_of_a_room(&home, &states, "spare", lang)?;
        assert_eq!(page.only("h1")?.words(), "Zimmer-C");
        assert_eq!(page.all("li").len(), 0);
        let says = words::EMPTY_ROOM.text(lang);
        assert!(page.only("main")?.words().contains(says), "{says:?}");
        // It can still get another name.
        let forms = page.all("form").into_iter();
        let mut words = forms.map(|form| hidden(form, field::ACTION));
        assert!(words.any(|word| word == Some(serving::RENAME)));
    }
    Ok(())
}

/// A robot is in it, and no page has a tile for one. The room is not empty, so
/// there is no button to remove it.
#[test]
fn a_room_with_something_that_no_page_shows_says_so() -> TestResult {
    let room = Area::new("spare", "Zimmer-C", "door");
    for (lang, says) in [
        (
            Lang::En,
            "There is something in this room that has no page here yet.",
        ),
        (
            Lang::De,
            "In diesem Raum ist etwas, das hier noch keine Seite hat.",
        ),
        (
            Lang::Tr,
            "Bu odada burada henüz sayfası olmayan bir şey var.",
        ),
    ] {
        let theme = Theme::default_in(lang);
        let page = html::document(&pages(&theme, lang).room(&RoomView {
            room: &room,
            devices: &[],
            states: &States::new(),
            is_empty: false,
        }))?;
        let main = page.only("main")?;
        assert!(main.words().contains(says), "{}", main.words());
        assert!(!main.words().contains(words::EMPTY_ROOM.text(lang)));
        assert!(!main.words().contains(words::REMOVE_ROOM.text(lang)));
    }
    Ok(())
}

/// A room that nobody needs any more. One with something in it has no button to
/// remove it.
#[test]
fn an_empty_room_can_be_removed() -> TestResult {
    let (home, states) = furnished();
    for (lang, says) in [
        (Lang::En, "Remove this room"),
        (Lang::De, "Diesen Raum entfernen"),
        (Lang::Tr, "Bu odayı kaldır"),
    ] {
        let removes = |room: &str| -> Result<Vec<Element>, String> {
            let page = page_of_a_room(&home, &states, room, lang)?;
            let forms = page.all("form").into_iter();
            let removes = |form: &&Element| hidden(form, field::ACTION) == Some("remove_room");
            Ok(forms.filter(removes).cloned().collect())
        };
        assert_eq!(removes("living")?, []);
        let forms = removes("spare")?;
        let [form] = forms.as_slice() else {
            return Err(format!("{} forms", forms.len()).into());
        };
        assert_eq!(form.get("method"), Some("post"));
        assert_eq!(form.get("action"), Some("/room/spare"));
        assert_eq!(hidden(form, field::TOKEN), Some(FORM_TOKEN));
        let button = form.only("button")?;
        assert_eq!(button.get("type"), Some("submit"));
        assert_eq!(button.words(), says);
    }
    Ok(())
}

/// The open page hears that the room is gone before the browser is at the next
/// one. It must not take the browser back to a page that is not there.
#[test]
fn whoever_removes_a_room_is_on_the_way_home() -> TestResult {
    let script = script()?;
    let (_, gone) = script
        .split_once("answer.status === 404")
        .ok_or("nobody asks whether the page is still there")?;
    let (when, _) = gone.split_once('{').ok_or("no end")?;
    assert_eq!(when, " && performance.now() - left > inTime) ");
    let (_, sent) = script
        .split_once("addEventListener(\"submit\"")
        .ok_or("no form is sent")?;
    let (by_itself, _) = sent.split_once("return;").ok_or("no end")?;
    assert!(by_itself.contains("if (!place) {"), "{by_itself}");
    assert!(
        by_itself.contains("left = performance.now();"),
        "{by_itself}"
    );
    Ok(())
}

/// A room without a tile is not on the page of the home. Its name is at the end,
/// because nothing else leads to it. It need not be empty: a robot has no tile
/// yet.
#[test]
fn the_home_names_the_rooms_without_a_tile_at_the_end() -> TestResult {
    let (mut home, states) = furnished();
    home.add_area(Area::new("attic", " ", "door"));
    for (lang, says, unnamed) in [
        (Lang::En, "Other rooms", "Room without a name"),
        (Lang::De, "Weitere Räume", "Raum ohne Namen"),
        (Lang::Tr, "Diğer odalar", "Adsız oda"),
    ] {
        let page = page_of(&home, &states, lang)?;
        let last = page
            .only("main")?
            .elements()
            .last()
            .ok_or("an empty page")?;
        assert_eq!(last.name, "nav");
        let heading = last.only("h2")?;
        assert_eq!(heading.words(), says);
        assert_eq!(last.get("aria-labelledby"), heading.get("id"));
        let links = last.all("a").into_iter();
        let links: Vec<_> = links.map(|a| (a.words(), a.get("href"))).collect();
        assert_eq!(
            links,
            [
                ("Zimmer-C".to_owned(), Some("/room/spare")),
                (unnamed.to_owned(), Some("/room/attic")),
            ]
        );
    }
    // A home without one, and one without any device.
    let (home, states) = home_with(1, 0, 0);
    let page = page_of(&home, &states, Lang::En)?;
    assert!(!page.words().contains("Other rooms"));
    Ok(())
}

/// Every room on the page of the home leads to its own page. What is in no room
/// has none.
#[test]
fn a_room_on_the_home_leads_to_its_page() -> TestResult {
    let (home, states) = furnished();
    let page = page_of(&home, &states, Lang::En)?;
    let mut rooms = Vec::new();
    for heading in page.all("h2") {
        let link = heading.all("a").first().and_then(|a| a.get("href"));
        rooms.push((heading.words(), link));
    }
    let expected = [
        ("Favourites", None),
        ("Scenes", None),
        ("Zimmer-A", Some("/room/living")),
        ("Zimmer-B", Some("/room/bed")),
        ("Other", None),
        ("Other rooms", None),
    ];
    assert_eq!(rooms, expected.map(|(name, link)| (name.to_owned(), link)));
    Ok(())
}

/// How many lights, blinds and doors there are, and the buttons for that.
type Case = ((usize, usize, usize), &'static [Together]);

/// One lamp has a button of its own. For two of a kind there is one for both.
/// Doors alone have none: nobody closes a garage by "All blinds down".
#[test]
fn there_is_a_button_for_everything_of_a_kind() -> TestResult {
    use Together::{BlindsDown, EverythingClosed, LightsOff};
    let cases: [Case; 9] = [
        ((0, 0, 0), &[]),
        ((1, 0, 0), &[]),
        ((2, 0, 0), &[LightsOff]),
        ((0, 1, 0), &[]),
        ((0, 2, 0), &[BlindsDown]),
        ((1, 1, 0), &[]),
        ((0, 1, 1), &[BlindsDown, EverythingClosed]),
        ((0, 0, 2), &[]),
        ((3, 2, 1), &[LightsOff, BlindsDown, EverythingClosed]),
    ];
    for ((lights, blinds, doors), expected) in cases {
        let (home, states) = home_with(lights, blinds, doors);
        let what = format!("{lights} lights, {blinds} blinds, {doors} doors");
        for (page, address) in [
            (page_of(&home, &states, Lang::En)?, serving::ACTION),
            (page_of_a_room(&home, &states, "a", Lang::En)?, "/room/a"),
        ] {
            let forms = for_all(&page);
            let offered: Vec<Together> = forms.iter().map(|(what, _)| *what).collect();
            assert_eq!(offered, expected, "{what}");
            for (_, form) in forms {
                assert_eq!(form.get("method"), Some("post"));
                let back = format!("{address}#together");
                assert_eq!(form.get("action"), Some(&*back), "{what}");
                assert_eq!(hidden(form, field::TOKEN), Some(FORM_TOKEN));
                assert_eq!(hidden(form, field::ENTITY), None);
                assert_eq!(form.only("button")?.get("type"), Some("submit"));
            }
            let place = page.by_id("together");
            assert_eq!(place.is_some(), !expected.is_empty(), "{what}");
        }
    }
    Ok(())
}

#[test]
fn a_button_for_all_says_what_it_does() -> TestResult {
    let (home, states) = home_with(2, 2, 0);
    for lang in Lang::ALL {
        let page = page_of(&home, &states, lang)?;
        let said: Vec<String> = for_all(&page).iter().map(|(_, one)| one.words()).collect();
        let expected = [words::LIGHTS_OFF, words::BLINDS_DOWN].map(|one| one.text(lang));
        assert_eq!(said, expected);
    }
    Ok(())
}

/// Whoever presses "All blinds down" does not mean the garage. The button asks
/// first, and says what else would close.
#[test]
fn a_door_does_not_close_without_a_question() -> TestResult {
    let (mut home, mut states) = home_with(0, 2, 1);
    home.add_entity(Entity::new("cover.x", "Tor", Domain::Cover, Some("a")));
    states.insert("cover.x".to_owned(), cover(Some("gate")));
    for lang in Lang::ALL {
        for page in [
            page_of(&home, &states, lang)?,
            page_of_a_room(&home, &states, "a", lang)?,
        ] {
            let place = page.by_id("together").ok_or("no buttons")?;
            let question = place.only("details")?;
            assert_eq!(question.get("open"), None);
            let asks = question.only("summary")?.words();
            assert_eq!(asks, words::BLINDS_DOWN.text(lang));
            let says = words::CLOSE_THESE_TOO.text(lang);
            assert!(question.words().contains(says), "{says:?}");
            // Only what is no blind has a name here.
            let names: Vec<String> = question.all("bdi").iter().map(|one| one.words()).collect();
            assert_eq!(names, ["Ding-3", "Tor"]);
            // The answer that leaves the doors alone comes first, and there is
            // no other way to either of them.
            let answers: Vec<(Together, String)> = for_all(question)
                .into_iter()
                .map(|(what, form)| (what, form.words()))
                .collect();
            let only = words::ONLY_BLINDS.text(lang).to_owned();
            let all = words::EVERYTHING_CLOSED.text(lang).to_owned();
            assert_eq!(
                answers,
                [
                    (Together::BlindsDown, only),
                    (Together::EverythingClosed, all)
                ]
            );
            assert_eq!(for_all(&page).len(), 2);
        }
    }
    let (home, states) = home_with(0, 2, 0);
    let page = page_of(&home, &states, Lang::En)?;
    let place = page.by_id("together").ok_or("no buttons")?;
    assert_eq!(place.all("details").len(), 0, "there is nothing to ask");
    Ok(())
}

/// What Home Assistant knows besides a blind can hurt somebody when it closes,
/// or should stay open. A cover that has not said what it is may be any of
/// them: a garage door on a relay often says nothing.
#[test]
fn a_blind_is_what_covers_a_window() {
    for (class, is_one) in [
        (None, false),
        (Some("blind"), true),
        (Some("curtain"), true),
        (Some("shade"), true),
        (Some("shutter"), true),
        (Some("awning"), false),
        (Some("damper"), false),
        (Some("door"), false),
        (Some("garage"), false),
        (Some("gate"), false),
        (Some("window"), false),
        (Some("portcullis"), false),
    ] {
        assert_eq!(is_blind(&cover(class)), is_one, "{class:?}");
    }
}

/// Two blinds, and besides them `others` that are called Tor-0, Tor-1 and so
/// on. Returns the names in the question of their room, and its answers.
fn asks_about(
    blinds: usize,
    others: &[EntityState],
    says: &str,
) -> Result<(Vec<String>, Vec<Together>), Box<dyn std::error::Error>> {
    let (mut home, mut states) = home_with(0, blinds, 0);
    for (number, state) in others.iter().enumerate() {
        let (id, name) = (format!("cover.x{number}"), format!("Tor-{number}"));
        home.add_entity(Entity::new(&*id, name, Domain::Cover, Some("a")));
        states.insert(id, state.clone());
    }
    let page = page_of_a_room(&home, &states, "a", Lang::En)?;
    let place = page.by_id("together").ok_or("no buttons")?;
    let question = place.only("details")?;
    let asked = question.only("p")?.words();
    assert!(asked.starts_with(says), "{asked:?}");
    let answers = for_all(&page).iter().map(|(what, _)| *what).collect();
    let names = question.all("bdi").iter().map(|one| one.words()).collect();
    Ok((names, answers))
}

/// What comes into the home after somebody has read the question is not in it,
/// and must not close with the rest. So the answer says what has been named.
#[test]
fn the_answer_says_what_the_question_has_named() -> TestResult {
    let named = |form: &Element| -> Vec<String> {
        let fields = form.all("input").into_iter();
        let fields = fields.filter(|one| one.get("name") == Some("named"));
        let ids = fields.filter_map(|one| Some(one.get("value")?.to_owned()));
        ids.collect()
    };
    let (home, states) = home_with(2, 2, 2);
    for page in [
        page_of(&home, &states, Lang::En)?,
        page_of_a_room(&home, &states, "a", Lang::En)?,
    ] {
        let place = page.by_id("together").ok_or("no buttons")?;
        assert_eq!(place.all("bdi").len(), 2);
        for (what, form) in for_all(&page) {
            let expected: &[&str] = match what {
                Together::EverythingClosed => &["cover.5", "cover.6"],
                _ => &[],
            };
            assert_eq!(named(form), expected, "{what:?}");
        }
    }
    Ok(())
}

/// Whoever has written down a garage door has perhaps not said that it is one.
#[test]
fn what_has_not_said_that_it_is_a_blind_is_in_the_question() -> TestResult {
    use Together::{BlindsDown, EverythingClosed};
    let (names, answers) = asks_about(2, &[cover(None)], "Close these too? ")?;
    assert_eq!(names, ["Tor-0"]);
    assert_eq!(answers, [BlindsDown, EverythingClosed]);
    // Where nothing has said it there are no blinds to close alone, and they
    // are not there "too" either.
    let garage = cover(Some("garage"));
    for others in [[cover(None), cover(None)], [cover(None), garage]] {
        let (names, answers) = asks_about(0, &others, "Close these? ")?;
        assert_eq!(names, ["Tor-0", "Tor-1"]);
        assert_eq!(answers, [EverythingClosed]);
    }
    // One alone has its own button, as a blind has.
    let (home, mut states) = home_with(0, 1, 0);
    states.insert("cover.1".to_owned(), cover(None));
    let page = page_of_a_room(&home, &states, "a", Lang::En)?;
    assert_eq!(for_all(&page).len(), 0);
    Ok(())
}

/// A cover that has not said where it is since the home was started closes like
/// every other one.
#[test]
fn what_nobody_knows_the_place_of_is_in_the_question() -> TestResult {
    use Together::{BlindsDown, EverythingClosed};
    let somewhere = |class: Option<&str>| EntityState {
        state: "unknown".to_owned(),
        ..cover(class)
    };
    for class in [None, Some("garage")] {
        let (names, answers) = asks_about(1, &[somewhere(class)], "Close these too? ")?;
        assert_eq!(names, ["Tor-0"], "{class:?}");
        assert_eq!(answers, [BlindsDown, EverythingClosed], "{class:?}");
    }
    // And a blind is one of the blinds.
    let garage = cover(Some("garage"));
    let (names, answers) = asks_about(0, &[somewhere(Some("blind")), garage], "Close these too? ")?;
    assert_eq!(names, ["Tor-1"]);
    assert_eq!(answers, [BlindsDown, EverythingClosed]);
    Ok(())
}

/// A cover that only opens has no part in it, and neither has one that does
/// not answer.
#[test]
fn only_what_can_close_counts() -> TestResult {
    let only_opens = EntityState::on_off("open")
        .with_string("device_class", "garage")
        .with_number("supported_features", 1.0);
    for other in [Some(only_opens), Some(EntityState::unavailable()), None] {
        let (mut home, mut states) = home_with(0, 2, 0);
        home.add_entity(Entity::new("cover.x", "Tor", Domain::Cover, Some("a")));
        if let Some(state) = &other {
            states.insert("cover.x".to_owned(), state.clone());
        }
        let page = page_of_a_room(&home, &states, "a", Lang::En)?;
        let offered: Vec<Together> = for_all(&page).iter().map(|(what, _)| *what).collect();
        assert_eq!(offered, [Together::BlindsDown], "{other:?}");
        let place = page.by_id("together").ok_or("no buttons")?;
        assert_eq!(place.all("bdi").len(), 0, "{other:?}");
    }
    Ok(())
}

#[test]
fn a_word_for_everything_is_no_word_for_a_device() {
    for what in Together::ALL {
        assert_eq!(Together::from_word(what.word()), Some(what));
        let of_a_tile = cave_home_portal::viewmodel::ActionKind::from_word(what.word());
        assert_eq!(of_a_tile, None);
    }
    assert_eq!(Together::from_word("turn_off"), None);
    assert_eq!(Together::from_word(""), None);
}
