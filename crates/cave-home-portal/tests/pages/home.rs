// SPDX-License-Identifier: Apache-2.0
//! The page of the home.

use crate::html::{self, Element};
use crate::{
    DEVICE_SIGN_IN, FORM_TOKEN, States, TestResult, furnished, page_of, page_of_a_room, pages,
};
use cave_home_portal::area::{Area, Domain, Entity, Home};
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::card::Card;
use cave_home_portal::cluster::operator_dashboard;
use cave_home_portal::dashboard::{Dashboard, View};
use cave_home_portal::label::{Lang, Phrase};
use cave_home_portal::page::HomeView;
use cave_home_portal::serving;
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::{Surface, ViewMode};
use cave_home_portal::viewmodel::{ActionKind, EntityState, UNHEARD};
use cave_home_portal::words;

/// The section whose heading says `heading`.
fn section<'a>(page: &'a Element, heading: &str) -> Result<&'a Element, String> {
    page.all("section")
        .into_iter()
        .find(|section| section.only("h2").is_ok_and(|h2| h2.words() == heading))
        .ok_or_else(|| format!("no section {heading:?}"))
}

/// The tile of a device in a section.
fn tile<'a>(section: &'a Element, name: &str) -> Result<&'a Element, String> {
    section
        .all("li")
        .into_iter()
        .find(|tile| tile.everything().iter().any(|one| one.words() == name))
        .ok_or_else(|| format!("no tile {name:?}"))
}

fn headings(page: &Element) -> Vec<String> {
    page.all("section")
        .iter()
        .filter_map(|section| section.only("h2").ok())
        .map(Element::words)
        .collect()
}

fn status(tile: &Element) -> String {
    tile.all_with_class("status")
        .iter()
        .map(|status| status.words())
        .collect()
}

#[test]
fn a_page_is_whole_in_every_language() -> TestResult {
    let (home, states) = furnished();
    for lang in Lang::ALL {
        for (home, states) in [(&home, &states), (&Home::new(), &States::new())] {
            let page = page_of(home, states, lang)?;
            assert_eq!(page.get("lang"), Some(lang.tag()));
            let theme = Theme::default_in(lang);
            assert_eq!(page.only("h1")?.words(), theme.brand);
            assert_eq!(page.only("title")?.words(), theme.brand);
            page.only("main")?;
            let metas = page.all("meta");
            assert!(
                metas
                    .iter()
                    .any(|meta| meta.get("charset") == Some("utf-8"))
            );
            let viewport = metas
                .iter()
                .find(|meta| meta.get("name") == Some("viewport"))
                .and_then(|meta| meta.get("content"))
                .ok_or("no viewport")?;
            // Whoever wants the page larger can have it larger.
            assert_eq!(viewport, "width=device-width, initial-scale=1");
        }
    }
    Ok(())
}

/// A screen reader goes from heading to heading: the home, its rooms, their
/// devices, and no step is left out.
#[test]
fn the_headings_are_the_home_its_rooms_and_their_devices() -> TestResult {
    let (home, states) = furnished();
    for (home, states) in [(&home, &states), (&Home::new(), &States::new())] {
        let page = page_of(home, states, Lang::En)?;
        let levels: Vec<u32> = page
            .everything()
            .iter()
            .filter_map(|element| element.name.strip_prefix('h')?.parse().ok())
            .collect();
        assert_eq!(levels.first(), Some(&1));
        for pair in levels.windows(2) {
            assert!(pair[1] <= pair[0] + 1, "{levels:?}");
        }
    }
    Ok(())
}

#[test]
fn every_room_is_a_section_with_its_devices() -> TestResult {
    let (home, states) = furnished();
    let page = page_of(&home, &states, Lang::En)?;
    // The room without a device is not there, and what has no room is.
    assert_eq!(
        headings(&page),
        ["Favourites", "Scenes", "Zimmer-A", "Zimmer-B", "Other"]
    );
    let living = section(&page, "Zimmer-A")?;
    // Its scene is above, with all others.
    assert_eq!(living.all("li").len(), 6);
    assert_eq!(status(tile(living, "Ding-1")?), "On");
    assert_eq!(status(tile(living, "Ding-2")?), "Off");
    assert_eq!(status(tile(living, "Ding-4")?), "Locked");
    assert_eq!(status(tile(living, "Ding-5")?), "Unlocked");
    assert_eq!(status(tile(living, "Ding-6")?), "Open");
    let bed = section(&page, "Zimmer-B")?;
    // A thermostat says how warm it is and whether it is on: the colour of
    // the tile alone would not be enough.
    assert_eq!(status(tile(bed, "Ding-8")?), "21° · On");
    assert_eq!(status(tile(bed, "Ding-10")?), "4.2 kW");
    assert_eq!(
        section(&page, "Other")?.only("h3")?.words(),
        "Ding-15",
        "its room does not exist"
    );
    Ok(())
}

/// A scene has its place above the rooms. In its room it is a second button for
/// the same thing, unless the room has nothing else: then nothing else would
/// lead to that room.
#[test]
fn a_scene_is_on_the_page_once() -> TestResult {
    let mut home = Home::new();
    home.add_area(Area::new("living", "Zimmer-A", "sofa"));
    home.add_area(Area::new("bed", "Zimmer-B", "bed"));
    for (id, name, domain, room) in [
        ("light.a", "Ding-1", Domain::Light, "living"),
        ("scene.a", "Ding-2", Domain::Scene, "living"),
        ("scene.b", "Ding-3", Domain::Scene, "bed"),
    ] {
        home.add_entity(Entity::new(id, name, domain, Some(room)));
    }
    let page = page_of(&home, &States::new(), Lang::En)?;
    assert_eq!(headings(&page), ["Scenes", "Zimmer-A", "Zimmer-B"]);
    for (heading, names) in [
        ("Scenes", &["Ding-2", "Ding-3"][..]),
        ("Zimmer-A", &["Ding-1"]),
        ("Zimmer-B", &["Ding-3"]),
    ] {
        let tiles = section(&page, heading)?.all("li").into_iter();
        let tiles: Vec<String> = tiles.map(Element::words).collect();
        assert_eq!(tiles.len(), names.len(), "{heading}: {tiles:?}");
        for (tile, name) in tiles.iter().zip(names) {
            assert!(tile.contains(name), "{heading}: {tiles:?}");
        }
    }
    // The page of the room has everything that is in it.
    let room = page_of_a_room(&home, &States::new(), "living", Lang::En)?;
    assert_eq!(room.all("li").len(), 2);
    Ok(())
}

#[test]
fn a_section_has_the_name_its_heading_says() -> TestResult {
    let (home, states) = furnished();
    let page = page_of(&home, &states, Lang::De)?;
    for section in page.all("section") {
        let by = section.get("aria-labelledby").ok_or("not labelled")?;
        let heading = section.by_id(by).ok_or("labelled by something else")?;
        assert_eq!(heading.name, "h2");
        // Styled lists are no lists for some screen readers without this.
        assert_eq!(section.only("ul")?.get("role"), Some("list"));
    }
    Ok(())
}

/// Every button works without a script: it is a form that says which device,
/// what to do, and brings back what the server gave.
#[test]
fn every_button_is_a_form_of_its_own() -> TestResult {
    let (home, states) = furnished();
    for lang in Lang::ALL {
        let page = page_of(&home, &states, lang)?;
        let places = page.all("li").into_iter();
        let forms: Vec<&Element> = places.flat_map(|place| place.all("form")).collect();
        // Nine devices, one of them among the favourites as well. The scene is
        // one of them, and only above the rooms.
        assert_eq!(forms.len(), 10);
        // And the button for all lights.
        assert_eq!(page.all("form").len(), 11);
        assert_eq!(page.all("button").len(), 11);
        for form in forms {
            assert_eq!(form.get("method"), Some("post"));
            let (address, _) = form
                .get("action")
                .and_then(|action| action.split_once('#'))
                .ok_or("a form without the place it comes back to")?;
            assert_eq!(address, serving::ACTION);
            let mut fields: Vec<(&str, &str)> = form
                .all("input")
                .iter()
                .map(|input| {
                    assert_eq!(input.get("type"), Some("hidden"));
                    (
                        input.get("name").unwrap_or_default(),
                        input.get("value").unwrap_or_default(),
                    )
                })
                .collect();
            let all = fields.len();
            fields.retain(|field| *field != (serving::field::SURE, serving::YES));
            let asks_first = fields.len() < all;
            let [entity, action, token] = fields.as_slice() else {
                return Err(format!("{fields:?}").into());
            };
            assert_eq!(entity.0, serving::field::ENTITY);
            assert!(home.entities().iter().any(|known| known.id == entity.1));
            assert_eq!(action.0, serving::field::ACTION);
            let kind = ActionKind::from_word(action.1).ok_or("no such action")?;
            assert_eq!(*token, (serving::field::TOKEN, FORM_TOKEN));
            // What the button says, and for which device: in a list of
            // buttons ten of them would be called "Turn on" otherwise.
            let button = form.only("button")?;
            assert_eq!(button.get("type"), Some("submit"));
            assert_eq!(asks_first, kind == ActionKind::Unlock);
            if asks_first {
                // It answers a question that has the name in it (entrances.rs).
                continue;
            }
            let name = &home
                .entities()
                .iter()
                .find(|known| known.id == entity.1)
                .ok_or("no such device")?
                .name;
            assert!(button.words().contains(kind.caption(lang)));
            assert!(button.words().contains(name.as_str()));
        }
    }
    Ok(())
}

/// After a button without a script the browser is where the button was: the
/// form names a place, and the place is on the page.
#[test]
fn a_button_comes_back_to_its_own_place() -> TestResult {
    let (home, states) = furnished();
    let page = page_of(&home, &states, Lang::Tr)?;
    let mut places = Vec::new();
    for place in page.all("li") {
        for form in place.all("form") {
            let (_, back) = form
                .get("action")
                .and_then(|action| action.split_once('#'))
                .ok_or("no place")?;
            assert_eq!(place.get("id"), Some(back));
            places.push(back);
        }
    }
    // The lamp is among the favourites and in its room: two places.
    places.retain(|id| id.ends_with("light.a"));
    assert_eq!(places, ["favourites-light.a", "room-1-light.a"]);
    Ok(())
}

#[test]
fn a_device_that_does_not_answer_says_so_and_what_to_try() -> TestResult {
    let (home, states) = furnished();
    for lang in Lang::ALL {
        let page = page_of(&home, &states, lang)?;
        let bed = section(&page, "Zimmer-B")?;
        for (name, hint) in [
            ("Ding-13", words::CHECK_POWER),
            // This one is known and has never said anything.
            ("Ding-14", words::CHECK_BATTERY),
        ] {
            let silent = tile(bed, name)?;
            assert_eq!(status(silent), Phrase::Unavailable.text(lang));
            assert!(silent.words().contains(hint.text(lang)), "{name}");
            assert_eq!(silent.all("button").len(), 0, "{name}");
        }
        // A hint is for a device that does not answer.
        assert!(
            !tile(bed, "Ding-8")?
                .words()
                .contains(words::CHECK_POWER.text(lang))
        );
    }
    Ok(())
}

/// A number is a state only where the tile shows it, and what a device has
/// not said is not on its tile.
#[test]
fn a_tile_says_no_more_than_the_device() -> TestResult {
    let nothing = || EntityState::on_off("");
    let unknown = || EntityState::on_off("unknown");
    let warm = "current_temperature";
    let cases = [
        // How bright a lamp is set does not say whether it is on.
        (
            Domain::Light,
            nothing().with_number("brightness", 200.0),
            "Unknown",
            false,
        ),
        (
            Domain::Cover,
            nothing().with_number("position", 40.0),
            "Open",
            true,
        ),
        (
            Domain::Cover,
            unknown().with_number("position", 0.0),
            "Closed",
            false,
        ),
        (
            Domain::Sensor,
            nothing().with_number("value", 7.0),
            "7",
            false,
        ),
        (
            Domain::Sensor,
            unknown().with_number("value", 7.0),
            "7",
            false,
        ),
        // A thermostat that has said how warm it is and not whether it is on,
        (
            Domain::Climate,
            nothing().with_number(warm, 19.0),
            "19°",
            false,
        ),
        (
            Domain::Climate,
            unknown().with_number(warm, 19.0),
            "19°",
            false,
        ),
        // one that has said both,
        (
            Domain::Climate,
            EntityState::on_off("off").with_number(warm, 19.0),
            "19° · Off",
            false,
        ),
        (
            Domain::Climate,
            EntityState::on_off("heat").with_number(warm, 19.0),
            "19° · On",
            true,
        ),
        // and one without a thermometer, or that has not said how warm it is.
        (Domain::Climate, EntityState::on_off("heat"), "On", true),
        (Domain::Climate, unknown(), "Not responding", false),
    ];
    let theme = Theme::cave_home_default();
    for (domain, state, words, on) in cases {
        let entity = Entity::new("x", "Ding", domain, None::<String>);
        let tile = html::fragment(&pages(&theme, Lang::En).tile(&entity, Some(&state)))?;
        assert_eq!(status(&tile), words, "{domain:?}, {state:?}");
        assert_eq!(tile.has_class("on"), on, "{domain:?}, {state:?}");
        let silent = words == "Not responding";
        assert_eq!(tile.has_class("silent"), silent, "{domain:?}, {state:?}");
    }
    Ok(())
}

/// "Unknown" alone looks as if something were broken.
#[test]
fn a_device_that_was_never_heard_of_says_so() -> TestResult {
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let entity = Entity::new("x", "Ding", Domain::Light, None::<String>);
        let hints = |state: &EntityState| -> Result<Vec<String>, String> {
            let tile = html::fragment(&pages(&theme, lang).tile(&entity, Some(state)))?;
            let hints = tile.all_with_class("hint").into_iter();
            Ok(hints.map(Element::words).collect())
        };
        let [never, power] = [words::NEVER_HEARD, words::CHECK_POWER].map(|one| one.text(lang));
        let unheard = |state: &str| EntityState::on_off(state).with_string(UNHEARD, "yes");
        assert_eq!(hints(&unheard("unknown"))?, [never]);
        assert_eq!(hints(&unheard("unavailable"))?, [never, power]);
        assert_eq!(hints(&EntityState::on_off("unknown"))?, [""; 0]);
    }
    Ok(())
}

/// The colour of a tile only repeats what its words say.
#[test]
fn no_state_is_shown_by_colour_alone() -> TestResult {
    let states = [
        EntityState::on_off("on").with_number("current_temperature", 20.0),
        EntityState::on_off("off").with_number("current_temperature", 20.0),
        EntityState::on_off("locked").with_number("current_temperature", 20.0),
        EntityState::unavailable(),
    ];
    let theme = Theme::cave_home_default();
    let pages = pages(&theme, Lang::En);
    for domain in Domain::ALL {
        let entity = Entity::new("x", "Ding", domain, None::<String>);
        let mut seen: Vec<(bool, String)> = Vec::new();
        for state in &states {
            let tile = html::fragment(&pages.tile(&entity, Some(state)))?;
            let look = tile.has_class("on");
            let words = status(&tile);
            for (other_look, other_words) in &seen {
                assert!(
                    look == *other_look || words != *other_words,
                    "{domain:?}: {words:?} looks both ways"
                );
            }
            seen.push((look, words));
        }
    }
    Ok(())
}

#[test]
fn every_tile_has_a_drawing_that_a_screen_reader_skips() -> TestResult {
    let (home, states) = furnished();
    let page = page_of(&home, &states, Lang::En)?;
    for place in page.all("li") {
        let drawing = place.only("svg")?;
        assert!(drawing.elements().count() > 0);
    }
    for drawing in page.all("svg") {
        assert_eq!(drawing.get("aria-hidden"), Some("true"));
        assert_eq!(drawing.get("viewBox"), Some("0 0 24 24"));
    }
    Ok(())
}

/// In a small home the favourites would be all there is, once more.
#[test]
fn the_favourites_are_left_out_where_they_are_everything() -> TestResult {
    let mut home = Home::new();
    home.add_area(Area::new("a", "Zimmer-A", "sofa"));
    home.add_entity(Entity::new("l1", "Ding-1", Domain::Light, Some("a")));
    let page = page_of(&home, &States::new(), Lang::En)?;
    assert_eq!(headings(&page), ["Zimmer-A"]);
    home.add_entity(Entity::new("l2", "Ding-2", Domain::Light, Some("a")));
    let page = page_of(&home, &States::new(), Lang::En)?;
    assert_eq!(headings(&page), ["Favourites", "Zimmer-A"]);
    Ok(())
}

#[test]
fn a_home_with_many_rooms_has_links_to_them() -> TestResult {
    let mut home = Home::new();
    for number in 1..=4 {
        let id = format!("r{number}");
        home.add_area(Area::new(&*id, format!("Zimmer-{number}"), "sofa"));
        if number < 4 {
            let name = format!("Ding-{number}");
            home.add_entity(Entity::new(&*id, name, Domain::Light, Some(id.clone())));
        }
    }
    let page = page_of(&home, &States::new(), Lang::Tr)?;
    // Three rooms are seen at a glance. The fourth has nothing in it.
    let links = page.only("nav")?.all("a").into_iter();
    let links: Vec<String> = links.map(Element::words).collect();
    assert_eq!(links, ["Zimmer-4"]);
    home.add_entity(Entity::new("r4", "Ding-4", Domain::Light, Some("r4")));
    let page = page_of(&home, &States::new(), Lang::Tr)?;
    let nav = page.only("nav")?;
    assert_eq!(nav.get("aria-label"), Some("Odalar"));
    let links = nav.all("a");
    assert_eq!(links.len(), 4);
    for link in links {
        let id = link
            .get("href")
            .and_then(|to| to.strip_prefix('#'))
            .ok_or("a link to somewhere else")?;
        let heading = page.by_id(id).ok_or("a link to nothing")?;
        assert_eq!(heading.words(), link.words());
    }
    Ok(())
}

/// The first page of a new home says how the first device gets in.
#[test]
fn a_home_without_a_device_says_how_the_first_one_gets_in() -> TestResult {
    for lang in Lang::ALL {
        let page = page_of(&Home::new(), &States::new(), lang)?;
        let main = page.only("main")?;
        assert!(main.words().contains(Phrase::EmptyHome.text(lang)));
        assert_eq!(main.only("ol")?.all("li").len(), 3);
        let facts: Vec<String> = main.all("dd").iter().map(|dd| dd.words()).collect();
        assert_eq!(facts[..2], [DEVICE_SIGN_IN.address, DEVICE_SIGN_IN.name]);
        assert!(facts[2].contains(DEVICE_SIGN_IN.password_file));
        assert!(!facts[2].contains("{}"));
        assert_eq!(main.all("form").len(), 0);
    }
    // A room alone is no device.
    let mut home = Home::new();
    home.add_area(Area::new("a", "Zimmer-A", "sofa"));
    let page = page_of(&home, &States::new(), Lang::En)?;
    assert_eq!(page.only("ol")?.all("li").len(), 3);
    Ok(())
}

/// What a dashboard names and the home does not have is left out, and so is
/// a view with nothing to show.
#[test]
fn what_the_home_does_not_have_is_not_on_the_page() -> TestResult {
    let (home, states) = furnished();
    let mut dashboard = Dashboard::new();
    let card = |id: &str| Card::Entity {
        entity_id: id.to_owned(),
    };
    dashboard.push_view(View::new("Zimmer-X", "sofa", vec![card("light.gone")]));
    dashboard.push_view(View::new(
        "Zimmer-Y",
        "sofa",
        vec![
            card("light.gone"),
            Card::Glance {
                entity_ids: vec!["light.a".into(), "light.b".into(), "light.gone".into()],
            },
            // Already there.
            card("light.a"),
        ],
    ));
    dashboard.add_favorite("light.gone");
    dashboard.scenes.push("scene.gone".to_owned());
    let theme = Theme::cave_home_default();
    let page = pages(&theme, Lang::En).home(&HomeView {
        home: &home,
        dashboard: &dashboard,
        states: &states,
        mode: ViewMode::default(),
        has_energy: false,
        device_sign_in: DEVICE_SIGN_IN,
        has_calendars: false,
        lists: &[],
    });
    assert!(!page.contains("gone"));
    let page = html::document(&page)?;
    assert_eq!(headings(&page), ["Zimmer-Y"]);
    assert_eq!(page.all("li").len(), 2);
    Ok(())
}

/// Charter 6.3: what is for developers is not on the page of a household, not
/// even out of sight.
#[test]
fn nothing_for_developers_is_on_the_page_of_a_household() -> TestResult {
    let (home, states) = furnished();
    for lang in Lang::ALL {
        let mut dashboard = operator_dashboard(&home, lang);
        dashboard.views[0].cards.push(Card::RawEntity {
            entity_id: "sensor.a".to_owned(),
        });
        // The device is an ordinary one, the view is not.
        let device = Card::Entity {
            entity_id: "light.a".to_owned(),
        };
        dashboard.push_view(View::developer("Zimmer-D", "server", vec![device]));
        let theme = Theme::default_in(lang);
        let page = |dashboard: &Dashboard, mode| {
            pages(&theme, lang).home(&HomeView {
                home: &home,
                dashboard,
                states: &states,
                mode,
                has_energy: false,
                device_sign_in: DEVICE_SIGN_IN,
                has_calendars: false,
                lists: &[],
            })
        };
        let plain = auto_dashboard(&home, lang);
        for mode in [
            ViewMode::resident(Surface::Portal),
            ViewMode::resident(Surface::Mobile),
            ViewMode::developer(Surface::Mobile),
        ] {
            assert_eq!(page(&dashboard, mode), page(&plain, mode), "{mode:?}");
        }
        // A developer sees the view, and no empty heading or tile for the
        // cards nothing is drawn for yet.
        let developer = ViewMode::developer(Surface::Portal);
        let seen = html::document(&page(&dashboard, developer))?;
        let usual = html::document(&page(&plain, developer))?;
        let mut expected = headings(&usual);
        expected.push("Zimmer-D".to_owned());
        assert_eq!(headings(&seen), expected);
        assert_eq!(seen.all("li").len(), usual.all("li").len() + 1);
    }
    Ok(())
}
