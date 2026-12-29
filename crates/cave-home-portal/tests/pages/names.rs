// SPDX-License-Identifier: Apache-2.0
//! Names and values come from people and from devices, and can be anything.
//! On a page they are text, never a part of the page itself.

use crate::html::{self, Element, Node};
use crate::{DEVICE_SIGN_IN, States, TestResult, pages};
use cave_home_portal::area::{Area, Domain, Entity, Home};
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::page::{DeviceSignIn, DeviceView, Entry, HomeView, Pages, RoomView};
use cave_home_portal::serving::Address;
use cave_home_portal::theme::{Mode, Theme};
use cave_home_portal::view_mode::ViewMode;
use cave_home_portal::viewmodel::EntityState;
use cave_home_portal::words;

/// Names that would change the page if they were put into it as they are, in
/// a text, in an attribute, in an address.
fn unusual() -> Vec<String> {
    [
        "<b>Lamp</b>",
        "<script>document.title = 'x'</script>",
        "</li></ul></main>",
        "\"><h1>x</h1>",
        "\" onfocus=\"x()\" autofocus=\"",
        "' onfocus='x()",
        "Tom & Jerry",
        "&lt;b&gt;",
        "&amp;amp;",
        "a\"b'c`d",
        "javascript:x()",
        "{}",
        "%22%3E",
        "#?/../x",
        "Çalışma odası ışığı",
        "Großraumküchenarbeitsflächenbeleuchtung",
        "👨‍👩‍👧‍👦 Aile 🛋️",
        "לסלון",
        "مصباح غرفة المعيشة",
        // An override of the direction that nobody ends.
        "abc\u{202e}def",
        "\u{200f}\u{2067}Lampe",
        "two\nlines",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([
        "Donaudampfschifffahrtsgesellschaftskapitän".repeat(200),
        "Lampe ".repeat(500).trim_end().to_owned(),
    ])
    .collect()
}

/// How a page is built, without its texts and values.
fn shape(element: &Element) -> String {
    let inner: String = element.elements().map(shape).collect();
    let attributes: Vec<&str> = element
        .attributes
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    format!("({} {attributes:?} {inner})", element.name)
}

/// A page where every name and value is `name`.
fn page_with(name: &str, lang: Lang) -> Result<Element, Box<dyn std::error::Error>> {
    let mut home = Home::new();
    home.add_area(Area::new(name, name, name));
    for (number, domain) in Domain::ALL.into_iter().enumerate() {
        let id = format!("{number}{name}");
        home.add_entity(Entity::new(id, name, domain, Some(name)));
    }
    let states: States = home
        .entities()
        .iter()
        .map(|entity| {
            let state = EntityState::on_off(name)
                .with_number("value", 7.0)
                .with_string("unit", name)
                // Everything that a cover and a player can say for a button.
                .with_number("supported_features", 387.0);
            (entity.id.clone(), state)
        })
        .collect();
    let theme = Theme::new(name, Mode::Light, "#336699").map_err(|error| format!("{error:?}"))?;
    let page = Pages {
        theme: &theme,
        lang,
        form_token: name,
        alarms: &[],
        refused: None,
    }
    .home(&HomeView {
        home: &home,
        dashboard: &auto_dashboard(&home, lang),
        states: &states,
        mode: ViewMode::default(),
        has_energy: false,
        device_sign_in: DEVICE_SIGN_IN,
        has_calendars: false,
        lists: &[],
    });
    Ok(html::document(&page)?)
}

/// The page of a device where every name and value is `name`.
fn device_page_with(name: &str, lang: Lang) -> Result<Element, Box<dyn std::error::Error>> {
    let entity = |id: String, domain| Entity::new(id, name, domain, Some(name));
    let lamp = entity(format!("0{name}"), Domain::Light);
    let others: Vec<Entity> = Domain::ALL
        .into_iter()
        .zip(1..)
        .map(|(domain, number)| entity(format!("{number}{name}"), domain))
        .collect();
    let mut states: States = others
        .iter()
        .map(|other| (other.id.clone(), EntityState::on_off(name)))
        .collect();
    let shows = EntityState::on_off("on")
        .with_list("supported_color_modes", ["hs"])
        .with_list("effect_list", [name, "Ding"])
        .with_number("supported_features", 4.0)
        .with_string("effect", name)
        // A device can say anything.
        .with_string("color_mode", "hs")
        .with_string("colour", name);
    states.insert(lamp.id.clone(), shows);
    let theme = Theme::new(name, Mode::Light, "#336699").map_err(|error| format!("{error:?}"))?;
    let page = Pages {
        theme: &theme,
        lang,
        form_token: name,
        alarms: &[],
        refused: None,
    }
    .device(&DeviceView {
        device: &lamp,
        changed: None,
        others: &others,
        states: &states,
        rooms: &[Area::new(name, name, name)],
    });
    Ok(html::document(&page)?)
}

/// The page of a room where every name and value is `name`. It has two blinds
/// and a door, so that it asks before it closes them.
fn room_page_with(name: &str, lang: Lang) -> Result<Element, Box<dyn std::error::Error>> {
    let room = Area::new(name, name, name);
    let cover = |class: &str| {
        EntityState::on_off("open")
            .with_string("device_class", class)
            .with_number("supported_features", 3.0)
    };
    let mut states = States::new();
    let mut devices = Vec::new();
    for (number, class) in ["blind", "shade", "door", name].into_iter().enumerate() {
        let id = format!("{number}{name}");
        states.insert(id.clone(), cover(class));
        devices.push(Entity::new(id, name, Domain::Cover, Some(name)));
    }
    let theme = Theme::new(name, Mode::Light, "#336699").map_err(|error| format!("{error:?}"))?;
    let page = Pages {
        theme: &theme,
        lang,
        form_token: name,
        alarms: &[],
        refused: None,
    }
    .room(&RoomView {
        room: &room,
        devices: &devices.iter().collect::<Vec<_>>(),
        states: &states,
        is_empty: false,
    });
    Ok(html::document(&page)?)
}

#[test]
fn a_name_is_text_on_the_page_of_a_room_too() -> TestResult {
    let plain = shape(&room_page_with("Lampe", Lang::Tr)?);
    for name in unusual() {
        let page = room_page_with(&name, Lang::Tr).map_err(|error| format!("{name:?}: {error}"))?;
        assert_eq!(shape(&page), plain, "{name:?} changed the page");
        assert_eq!(page.only("h1")?.words(), name);
        assert_eq!(page.only("title")?.words(), format!("{name} – {name}"));
        // What would close besides the blinds.
        let asked = page.only("main")?.all_with_class("question");
        let named = asked.first().ok_or("no question")?.all("bdi");
        assert_eq!(named.len(), 2);
        assert!(named.iter().all(|one| one.words() == name));
        let fields = page.all("input").into_iter();
        let mut fields = fields.filter(|one| one.get("name") == Some("name"));
        let field = fields.next().ok_or("no field for the name")?;
        assert_eq!(field.get("value"), Some(&*name));
        let address = Address::Room(name);
        assert_eq!(Address::of(&address.path()), Some(address));
    }
    Ok(())
}

#[test]
fn a_name_is_text_on_the_page_of_a_device_too() -> TestResult {
    let plain = shape(&device_page_with("Lampe", Lang::De)?);
    for name in unusual() {
        let page =
            device_page_with(&name, Lang::De).map_err(|error| format!("{name:?}: {error}"))?;
        assert_eq!(shape(&page), plain, "{name:?} changed the page");
        assert_eq!(page.only("h1")?.words(), name);
        assert_eq!(page.only("title")?.words(), format!("{name} – {name}"));
        let lists = page.all("select");
        let [effects, rooms] = lists.as_slice() else {
            return Err("other lists".into());
        };
        let effect = effects.all("option")[0];
        assert_eq!(
            (effect.words().as_str(), effect.get("value")),
            (&*name, Some(&*name))
        );
        let room = rooms.all("option")[1];
        assert_eq!(
            (room.words().as_str(), room.get("value")),
            (&*name, Some(&*name))
        );
        for heading in page.all("h3") {
            assert_eq!(heading.words(), name);
        }
        // Whatever the id is, the page has an address that leads to it.
        let address = Address::Device(format!("0{name}"));
        let body = page.only("body")?;
        assert_eq!(body.get("data-forms"), Some(&*address.path()));
        assert_eq!(Address::of(&address.path()), Some(address));
    }
    Ok(())
}

#[test]
fn a_name_is_text_wherever_it_stands() -> TestResult {
    let plain = shape(&page_with("Lampe", Lang::De)?);
    for name in unusual() {
        let page = page_with(&name, Lang::De).map_err(|error| format!("{name:?}: {error}"))?;
        assert_eq!(shape(&page), plain, "{name:?} changed the page");
        assert_eq!(page.only("h1")?.words(), name);
        assert_eq!(page.only("title")?.words(), name);
        for heading in page.all("h3") {
            assert_eq!(heading.words(), name);
        }
        for input in page.all("input") {
            let value = input.get("value").ok_or("no value")?;
            match input.get("name") {
                // The number of the device goes before it.
                Some("entity") => {
                    let number = value.strip_suffix(&*name).ok_or("another name")?;
                    assert!(number.parse::<usize>().is_ok(), "{value}");
                }
                Some("token") => assert_eq!(value, name),
                _ => {}
            }
        }
    }
    Ok(())
}

/// A name that runs from right to left, or that turns the direction, turns
/// nothing around it: every one of them is alone in an element that is set
/// apart from the text around it, `<bdi>` or `dir="auto"`.
#[test]
fn a_name_does_not_turn_the_text_around_it() -> TestResult {
    let name = "abc\u{202e}def";
    let home = page_with(name, Lang::Tr)?;
    let device = device_page_with(name, Lang::Tr)?;
    let room = room_page_with(name, Lang::Tr)?;
    for (page, at_least) in [(home, 19), (device, 12), (room, 7)] {
        let mut names = 0;
        for element in page.only("body")?.everything() {
            for child in &element.children {
                let Node::Text(text) = child else { continue };
                if !text.contains('\u{202e}') {
                    continue;
                }
                names += 1;
                assert_eq!(element.children.len(), 1, "{element:?}");
                assert!(
                    element.name == "bdi" || element.get("dir") == Some("auto"),
                    "{element:?}"
                );
            }
        }
        assert!(names > at_least, "{names}");
    }
    Ok(())
}

#[test]
fn a_device_without_a_name_is_called_something() -> TestResult {
    for lang in Lang::ALL {
        for name in ["", "  ", "\t", "\u{200f}\u{200b}", "\u{feff}"] {
            let mut home = Home::new();
            home.add_area(Area::new("a", name, "sofa"));
            home.add_entity(Entity::new("l", name, Domain::Light, Some("a")));
            let states = States::from([("l".to_owned(), EntityState::on_off("on"))]);
            let page = crate::page_of(&home, &states, lang)?;
            let device = words::DEVICE_WITHOUT_NAME.text(lang);
            assert_eq!(page.only("h3")?.words(), device, "{name:?}");
            assert!(page.only("button")?.words().contains(device), "{name:?}");
            let room = words::ROOM_WITHOUT_NAME.text(lang);
            assert_eq!(page.only("h2")?.words(), room, "{name:?}");
        }
    }
    Ok(())
}

/// HTML does not allow these at all, escaped or not.
#[test]
fn a_character_that_no_page_may_have_is_left_out() -> TestResult {
    let theme = Theme::cave_home_default();
    let entity = Entity::new(
        "l",
        "La\u{0}m\u{1b}[1mp\u{7f}e\u{85}",
        Domain::Light,
        None::<String>,
    );
    let tile = pages(&theme, Lang::De).tile(&entity, None);
    assert_eq!(html::fragment(&tile)?.only("h3")?.words(), "Lam[1mpe");
    Ok(())
}

/// Two devices never get the same place on the page, whatever they are
/// called, and every place can be named in an address as it is.
#[test]
fn every_device_has_a_place_of_its_own() -> TestResult {
    let ids = [
        "a b", "a_b", "a~b", "a~20b", "a%20b", "a-b", "a.b", "A.b", "ä", "~", "", "\n", "é",
        "e\u{301}",
    ];
    let mut home = Home::new();
    for id in ids {
        home.add_entity(Entity::new(id, "Lampe", Domain::Light, None::<String>));
    }
    let states: States = ids
        .iter()
        .map(|id| ((*id).to_owned(), EntityState::on_off("on")))
        .collect();
    // The reader refuses an id that is there twice.
    let page = crate::page_of(&home, &states, Lang::En)?;
    let places = page.all("li");
    assert_eq!(places.len(), ids.len());
    for place in places {
        let id = place.get("id").ok_or("no id")?;
        assert!(
            id.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte)),
            "{id:?}"
        );
    }
    Ok(())
}

#[test]
fn what_a_person_typed_is_text_too() -> TestResult {
    for name in unusual() {
        let theme = Theme::new(&*name, Mode::Dark, "#336699").map_err(|e| format!("{e:?}"))?;
        let pages = Pages {
            theme: &theme,
            lang: Lang::En,
            form_token: &name,
            alarms: &[],
            refused: None,
        };
        for entry in [
            Entry::First { name: &name },
            Entry::Wrong { name: &name },
            Entry::WrongAgain { name: &name },
            Entry::Later { name: &name },
            Entry::Failed { name: &name },
            Entry::NoCookie { name: &name },
            Entry::OutForNow { name: &name },
        ] {
            let page = html::document(&pages.sign_in(entry))?;
            let field = page
                .all("input")
                .into_iter()
                .find(|input| input.get("name") == Some("name"))
                .ok_or("no field for the name")?;
            assert_eq!(field.get("value"), Some(name.as_str()));
        }
        let start = pages.home(&HomeView {
            home: &Home::new(),
            dashboard: &auto_dashboard(&Home::new(), Lang::En),
            states: &States::new(),
            mode: ViewMode::default(),
            has_energy: false,
            device_sign_in: DeviceSignIn {
                address: &name,
                name: &name,
                password_file: &name,
            },
            has_calendars: false,
            lists: &[],
        });
        let facts = html::document(&start)?;
        let facts: Vec<String> = facts.all("dd").iter().map(|dd| dd.words()).collect();
        assert_eq!(facts[..2], [name.clone(), name.clone()]);
        assert!(facts[2].contains(&name));
    }
    Ok(())
}
