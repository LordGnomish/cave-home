// SPDX-License-Identifier: Apache-2.0
//! Giving a device or a room another name, and a device another room.

use crate::html::{self, Element};
use crate::serving::{fits, script};
use crate::{FORM_TOKEN, States, TestResult, furnished, page_of_a_room, pages};
use cave_home_portal::area::{Area, Domain, Entity};
use cave_home_portal::label::Lang;
use cave_home_portal::page::DeviceView;
use cave_home_portal::serving::{LONGEST_NAME, RENAME, field};
use cave_home_portal::theme::Theme;
use cave_home_portal::words;

fn rooms() -> [Area; 2] {
    [
        Area::new("living", "Zimmer-A", "sofa"),
        Area::new("bed", "Zimmer-B", "bed"),
    ]
}

/// The page of a lamp in the room `room`, with something else that belongs to
/// it or without.
fn page(room: Option<&str>, others: &[Entity], lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::document(&pages(&theme, lang).device(&DeviceView {
        device: &Entity::new("light.a", "Ding", Domain::Light, room),
        changed: None,
        past: None,
        others,
        states: &States::new(),
        rooms: &rooms(),
    }))
}

/// The form for the name, and the heading one opens it with.
fn form(page: &Element) -> Result<(&Element, String), String> {
    let details = page.all("details").into_iter();
    let mut names = details.filter(|one| one.has_class("names"));
    let names = names.next().ok_or("no form for a name")?;
    if names.get("open").is_some() {
        return Err("it is open".to_owned());
    }
    Ok((names.only("form")?, names.only("summary")?.words()))
}

/// The field `name` of a form.
fn the_field<'a>(form: &'a Element, name: &str) -> Result<&'a Element, String> {
    let mut fields = form.everything().into_iter();
    fields
        .find(|one| one.get("name") == Some(name))
        .ok_or_else(|| format!("no field {name:?}"))
}

/// The words of the label for a field.
fn label(form: &Element, field: &Element) -> Result<String, String> {
    let id = field.get("id").ok_or("a field without an id")?;
    let mut labels = form.all("label").into_iter();
    let label = labels.find(|one| one.get("for") == Some(id));
    Ok(label.ok_or_else(|| format!("no label for {id:?}"))?.words())
}

/// A text that is written into a field: how long it may be, and what is there.
fn is_text(field: &Element, value: &str) {
    assert_eq!(field.get("type"), Some("text"));
    assert_eq!(field.get("value"), Some(value));
    assert_eq!(field.get("maxlength"), Some(&*LONGEST_NAME.to_string()));
    // No list of what was typed before, like the names of people.
    assert_eq!(field.get("autocomplete"), Some("off"));
}

#[test]
fn a_device_can_get_another_name_and_another_room() -> TestResult {
    for lang in Lang::ALL {
        let page = page(Some("bed"), &[], lang)?;
        let (form, heading) = form(&page)?;
        assert_eq!(heading, words::NAME_AND_ROOM.text(lang));
        assert_eq!(form.get("method"), Some("post"));
        assert_eq!(form.get("action"), Some("/device/light.a#here"));
        for (name, value) in [
            (field::ENTITY, "light.a"),
            (field::ACTION, RENAME),
            (field::TOKEN, FORM_TOKEN),
        ] {
            let field = the_field(form, name)?;
            assert_eq!(field.get("type"), Some("hidden"));
            assert_eq!(field.get("value"), Some(value));
        }
        let name = the_field(form, field::NAME)?;
        is_text(name, "Ding");
        assert!(name.get("required").is_some());
        assert_eq!(label(form, name)?, words::NAME.text(lang));

        let room = the_field(form, field::ROOM)?;
        assert_eq!(label(form, room)?, words::ROOM.text(lang));
        let choices: Vec<_> = room
            .all("option")
            .iter()
            .map(|one| (one.get("value"), one.words(), one.get("selected").is_some()))
            .collect();
        let none = words::NO_ROOM.text(lang).to_owned();
        assert_eq!(
            choices,
            [
                (Some(""), none, false),
                (Some("living"), "Zimmer-A".to_owned(), false),
                (Some("bed"), "Zimmer-B".to_owned(), true),
            ]
        );
        let new = the_field(form, field::NEW_ROOM)?;
        is_text(new, "");
        assert!(new.get("required").is_none());
        assert_eq!(label(form, new)?, words::NEW_ROOM.text(lang));
        assert_eq!(form.only("button")?.words(), words::SAVE.text(lang));
        // There is nothing else to take along.
        assert!(the_field(form, field::OTHERS).is_err());
    }
    Ok(())
}

#[test]
fn a_device_that_is_in_no_room_says_so() -> TestResult {
    // One room of these is not there any more.
    for room in [None, Some("attic")] {
        let page = page(room, &[], Lang::En)?;
        let (form, _) = form(&page)?;
        let choices = the_field(form, field::ROOM)?.all("option");
        let chosen: Vec<_> = choices
            .iter()
            .filter(|one| one.get("selected").is_some())
            .map(|one| one.get("value"))
            .collect();
        assert_eq!(chosen, [Some("")]);
        // There is no page of a room to go back to.
        assert_eq!(page.only("header")?.all("a").len(), 1);
    }
    Ok(())
}

/// A motion sensor measures the temperature as well, and both are in the room
/// where it is. The two lamps of one switch may be in two rooms.
#[test]
fn what_belongs_to_the_same_device_can_come_along() -> TestResult {
    let warm = Entity::new("sensor.a", "Ding-2", Domain::Sensor, None::<String>);
    for lang in Lang::ALL {
        let page = page(Some("bed"), std::slice::from_ref(&warm), lang)?;
        let (form, _) = form(&page)?;
        let others = the_field(form, field::OTHERS)?;
        assert_eq!(others.get("type"), Some("checkbox"));
        assert_eq!(others.get("value"), Some("yes"));
        assert!(others.get("checked").is_some());
        assert_eq!(label(form, others)?, words::TAKE_ALONG.text(lang));
    }
    Ok(())
}

#[test]
fn a_device_leads_back_to_its_room() -> TestResult {
    let page = page(Some("bed"), &[], Lang::En)?;
    let links: Vec<_> = page
        .only("header")?
        .all("a")
        .iter()
        .map(|a| (a.get("href"), a.words()))
        .collect();
    let home = Theme::default_in(Lang::En).brand;
    assert_eq!(
        links,
        [
            (Some("/"), home),
            (Some("/room/bed"), "Zimmer-B".to_owned())
        ]
    );
    Ok(())
}

#[test]
fn a_room_can_get_another_name() -> TestResult {
    let (home, states) = furnished();
    for lang in Lang::ALL {
        let page = page_of_a_room(&home, &states, "living", lang)?;
        let (form, heading) = form(&page)?;
        assert_eq!(heading, words::RENAME_ROOM.text(lang));
        assert_eq!(form.get("method"), Some("post"));
        assert_eq!(form.get("action"), Some("/room/living"));
        assert_eq!(the_field(form, field::ACTION)?.get("value"), Some(RENAME));
        let token = the_field(form, field::TOKEN)?;
        assert_eq!(token.get("value"), Some(FORM_TOKEN));
        let name = the_field(form, field::NAME)?;
        is_text(name, "Zimmer-A");
        assert!(name.get("required").is_some());
        assert_eq!(label(form, name)?, words::NAME.text(lang));
        assert_eq!(form.only("button")?.words(), words::SAVE.text(lang));
    }
    Ok(())
}

/// While somebody fills in the form another device comes into the home, and the
/// page takes over what is new. What they have written stays, and what they have
/// chosen, and a box that they have cleared stays empty.
#[test]
fn what_somebody_has_filled_in_stays() -> TestResult {
    let script = script()?;
    let (_, carried) = script
        .split_once("of old.querySelectorAll(\"")
        .ok_or("nothing stays")?;
    let (selector, carried) = carried.split_once('"').ok_or("no end")?;
    let other = Entity::new("light.b", "Ding", Domain::Light, None::<String>);
    let page = page(None, &[other], Lang::En)?;
    let (form, _) = form(&page)?;
    let fields = form.everything().into_iter();
    let fields: Vec<&Element> = fields
        .filter(|one| ["input", "select"].contains(&&*one.name))
        .filter(|one| one.get("type") != Some("hidden"))
        .collect();
    assert_eq!(fields.len(), 4, "a name, a room, a new one and a box");
    for field in fields {
        assert!(fits(field, selector), "{field:?} is not {selector:?}");
        assert!(field.get("id").is_some(), "{field:?}");
    }
    let (carried, _) = carried.split_once("\n      }").ok_or("no end")?;
    // A box has the same value with its tick and without.
    for what in ["value", "checked"] {
        let stays = format!("other.{what} = field.{what};");
        assert!(carried.contains(&stays), "no {what}");
    }
    Ok(())
}
