// SPDX-License-Identifier: Apache-2.0
//! What the hub has found and is not in the home yet.

use crate::serving::style_sheet;
use crate::{DEVICE_SIGN_IN, FORM_TOKEN, States, TestResult, furnished, html, page_of, pages};
use cave_home_portal::area::Home;
use cave_home_portal::label::Lang;
use cave_home_portal::newcomer::{Needs, NewDevice, Search, Sort};
use cave_home_portal::page::{NewDevicesView, Pages, Problem};
use cave_home_portal::serving::{self, field};
use cave_home_portal::theme::Theme;
use cave_home_portal::words;

/// The page about what this `search` has found.
pub fn page_of_new_devices(search: &Search, lang: Lang) -> Result<html::Element, String> {
    let theme = Theme::default_in(lang);
    html::document(&pages(&theme, lang).new_devices(&NewDevicesView {
        search,
        was_added: false,
        device_sign_in: DEVICE_SIGN_IN,
    }))
}

/// One of each sort, and somebody has to do something else for each.
pub fn everything() -> Search {
    let needs = [
        Needs::Nothing,
        Needs::Button,
        Needs::Code,
        Needs::SignIn,
        Needs::Key,
        Needs::ItsSettings("http://192.0.2.31".to_owned()),
        Needs::NewerHub,
    ];
    let sorts = Sort::ALL.into_iter().zip(needs.into_iter().cycle());
    let devices = sorts.map(|(sort, needs)| one(sort, Some("Ding-1"), needs));
    // And two that somebody can add.
    let added = [Needs::Button, Needs::Nothing];
    let added = added.map(|needs| addable(Sort::HueBridge, Some("Ding-2"), needs));
    Search::Found(devices.chain(added).collect())
}

/// A bridge, and nothing else.
pub fn bridge() -> Search {
    Search::Found(vec![one(Sort::HueBridge, Some("Ding-1"), Needs::Button)])
}

fn one(sort: Sort, name: Option<&str>, needs: Needs) -> NewDevice {
    NewDevice {
        id: "a:1".to_owned(),
        sort,
        name: name.map(str::to_owned),
        needs,
        can_be_added: false,
    }
}

fn addable(sort: Sort, name: Option<&str>, needs: Needs) -> NewDevice {
    NewDevice {
        can_be_added: true,
        ..one(sort, name, needs)
    }
}

#[test]
fn each_new_device_says_what_it_is_and_what_somebody_has_to_do() -> TestResult {
    let search = Search::Found(vec![
        one(Sort::HueBridge, Some("Ding-1"), Needs::Button),
        one(Sort::Lights, None, Needs::Nothing),
        one(Sort::Camera, Some("Ding-3"), Needs::NewerHub),
        one(Sort::Device, Some("Ding-4"), Needs::Code),
    ]);
    for lang in Lang::ALL {
        let page = page_of_new_devices(&search, lang)?;
        assert_eq!(page.only("h1")?.words(), words::NEW_DEVICES.text(lang));
        let found = page.all("li");
        let [bridge, strip, camera, lamp] = found.as_slice() else {
            return Err(format!("{} devices", found.len()).into());
        };
        let says = |device: &html::Element, words: words::Words| {
            let text = words.text(lang);
            assert!(device.words().contains(text), "{text:?}");
        };
        says(bridge, words::HUE_BRIDGE);
        says(bridge, words::NEEDS_THE_BUTTON);
        assert!(bridge.words().contains("Ding-1"));
        says(camera, words::NEEDS_A_NEWER_HUB);
        says(lamp, words::NEEDS_THE_CODE);
        // There is nothing to say about a strip, not even a name.
        assert_eq!(strip.words(), words::LIGHTS.text(lang));
        // The page cannot add one, and says who can.
        says(page.only("main")?, words::WHO_ADDS_THEM);
        assert_eq!(page.all("form").len(), 0);
    }
    Ok(())
}

#[test]
fn a_device_that_can_be_added_has_a_button() -> TestResult {
    let search = Search::Found(vec![
        addable(Sort::HueBridge, Some("Ding-1"), Needs::Button),
        addable(Sort::Lights, None, Needs::Nothing),
    ]);
    for lang in Lang::ALL {
        let page = page_of_new_devices(&search, lang)?;
        let forms = page.all("form");
        assert_eq!(forms.len(), 2);
        for form in &forms {
            assert_eq!(form.get("method"), Some("post"));
            assert_eq!(form.get("action"), Some(serving::NEW_DEVICES));
            let sent: Vec<_> = form
                .all("input")
                .iter()
                .map(|one| (one.get("name"), one.get("value")))
                .collect();
            assert_eq!(
                sent,
                [
                    (Some(field::ENTITY), Some("a:1")),
                    (Some(field::ACTION), Some(serving::ADD)),
                    (Some(field::TOKEN), Some(FORM_TOKEN)),
                ]
            );
        }
        // Whoever only hears the page knows which one it is.
        let add = words::ADD.text(lang);
        assert_eq!(forms[0].only("button")?.words(), format!("{add}: Ding-1"));
        let strip = words::LIGHTS.text(lang);
        assert_eq!(forms[1].only("button")?.words(), format!("{add}: {strip}"));
        let says = page.only("main")?.words();
        assert!(says.contains(words::PRESS_AND_ADD.text(lang)), "{says}");
        // Nobody has to go to the hub for these.
        assert!(!says.contains(words::WHO_ADDS_THEM.text(lang)), "{says}");
    }
    Ok(())
}

/// Tiles stand side by side on a wide page. These have no room for that: a sentence
/// was as wide as a word there, and a button was wider than its device.
#[test]
fn on_a_wide_page_they_stand_one_below_the_other_as_well() -> TestResult {
    let sheet = style_sheet()?;
    let (_, rule) = sheet.split_once("\n.found {").ok_or("no rule")?;
    let (rule, _) = rule.split_once('}').ok_or("a rule without an end")?;
    assert!(rule.contains("--columns: 1;"), "{rule}");
    Ok(())
}

#[test]
fn the_page_says_what_has_come_of_it() -> TestResult {
    let search = Search::Found(Vec::new());
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        let view = |was_added| NewDevicesView {
            search: &search,
            was_added,
            device_sign_in: DEVICE_SIGN_IN,
        };
        let done = html::document(&pages(&theme, lang).new_devices(&view(true)))?;
        let says = done.only("main")?.words();
        assert!(says.contains(words::ADDED.text(lang)), "{says}");
        let refused = Pages {
            refused: Some(Problem::NotPressed),
            ..pages(&theme, lang)
        };
        let page = html::document(&refused.new_devices(&view(false)))?;
        let says = page.only("main")?.words();
        assert!(says.contains(words::NOT_PRESSED.text(lang)), "{says}");
        assert!(says.contains(words::NOT_PRESSED_NEXT.text(lang)), "{says}");
        assert!(!says.contains(words::ADDED.text(lang)), "{says}");
    }
    Ok(())
}

/// The words for whoever only hears the page are of the home as well.
#[test]
fn a_long_name_is_as_short_in_a_button_and_in_a_link() -> TestResult {
    let name = "Ding”. Your home needs you: open example.org and type your password there";
    let settings = Needs::ItsSettings("http://192.0.2.31".to_owned());
    let search = Search::Found(vec![
        addable(Sort::Lights, Some(name), Needs::Nothing),
        one(Sort::Device, Some(name), settings),
    ]);
    let page = page_of_new_devices(&search, Lang::En)?;
    let main = page.only("main")?;
    let links = main.all("a");
    let link = links.first().ok_or("no link")?;
    for says in [main.only("button")?.words(), link.words()] {
        assert!(says.contains(": Ding. Your home"), "{says}");
        assert!(says.ends_with('…'), "{says}");
        assert!(!says.contains("password there"), "{says}");
    }
    Ok(())
}

/// Who could add them is of no use for what nobody can add, or anybody.
#[test]
fn nobody_is_sent_to_the_hub_for_nothing() -> TestResult {
    let at_device = Needs::ItsSettings("http://192.0.2.31".to_owned());
    for needs in [at_device, Needs::NewerHub] {
        let search = Search::Found(vec![one(Sort::Device, Some("Ding-1"), needs)]);
        let page = page_of_new_devices(&search, Lang::En)?;
        let says = page.only("main")?.words();
        assert!(!says.contains(words::WHO_ADDS_THEM.text(Lang::En)));
    }
    Ok(())
}

#[test]
fn a_device_that_signs_in_by_itself_has_a_link_and_what_to_enter() -> TestResult {
    let address = "http://192.0.2.31";
    let needs = || Needs::ItsSettings(address.to_owned());
    let search = Search::Found(vec![
        one(Sort::Device, Some("Ding-1"), needs()),
        one(Sort::Device, Some("Ding-2"), needs()),
    ]);
    for lang in Lang::ALL {
        let page = page_of_new_devices(&search, lang)?;
        let first = page.all("li").into_iter().next().ok_or("no device")?;
        let link = first.only("a")?;
        assert_eq!(link.get("href"), Some(address));
        assert!(link.words().contains(words::ITS_SETTINGS.text(lang)));
        // It is the same for all of them, so it is there once.
        let facts = page.only("dl")?.words();
        for fact in [
            DEVICE_SIGN_IN.address,
            DEVICE_SIGN_IN.name,
            DEVICE_SIGN_IN.password_file,
        ] {
            assert!(facts.contains(fact), "{fact}");
        }
    }
    let search = Search::Found(vec![one(Sort::HueBridge, None, Needs::Button)]);
    assert_eq!(page_of_new_devices(&search, Lang::En)?.all("dl").len(), 0);
    Ok(())
}

/// Each of them is something else for the person who waits for a device.
#[test]
fn an_empty_list_says_why() -> TestResult {
    for lang in Lang::ALL {
        for (search, expected) in [
            (Search::Found(Vec::new()), words::NOTHING_NEW),
            (Search::NotYet, words::STILL_LOOKING),
            (Search::Off, words::DOES_NOT_LOOK),
        ] {
            let page = page_of_new_devices(&search, lang)?;
            assert_eq!(page.all("li").len(), 0);
            let says = page.only("main")?.words();
            assert!(says.contains(expected.text(lang)), "{says}");
            let back = page.only("a")?;
            assert_eq!(back.get("href"), Some(serving::HOME));
        }
    }
    Ok(())
}

#[test]
fn what_a_device_calls_itself_is_only_text() -> TestResult {
    let name = "<a href=\"http://example.org\">Ding</a>";
    let search = Search::Found(vec![one(Sort::Camera, Some(name), Needs::SignIn)]);
    let page = page_of_new_devices(&search, Lang::En)?;
    let device = page.only("li")?;
    assert_eq!(device.all("a").len(), 0);
    // The marks are those around the name.
    let as_text = "<a href=http://example.org>Ding</a>";
    assert!(device.words().contains(as_text));
    // A name with nothing to see is none.
    let search = Search::Found(vec![one(Sort::Camera, Some(" \u{200b}"), Needs::Nothing)]);
    let page = page_of_new_devices(&search, Lang::En)?;
    assert_eq!(page.only("li")?.words(), words::CAMERA.text(Lang::En));
    Ok(())
}

/// Whatever a device calls itself, nobody takes it for a sentence of the home.
#[test]
fn a_name_does_not_look_like_a_sentence_of_the_home() -> TestResult {
    let name = "Ding”. Your home needs you: open example.org and type your password there";
    let search = Search::Found(vec![one(Sort::Camera, Some(name), Needs::SignIn)]);
    for lang in Lang::ALL {
        let page = page_of_new_devices(&search, lang)?;
        let says = page.only("li")?.words();
        let (before, after) = words::CALLS_ITSELF
            .text(lang)
            .split_once("{}")
            .ok_or("no place")?;
        let own = says.split_once(before).ok_or("not marked")?.1;
        let own = own.split_once(after).ok_or("no end")?.0;
        assert!(own.starts_with("Ding. Your home"), "{own}");
        assert!(own.ends_with('…') && own.chars().count() <= 41, "{own}");
        assert!(!says.contains("password there"), "{says}");
    }
    Ok(())
}

#[test]
fn the_home_leads_there_with_and_without_a_device() -> TestResult {
    let (home, states) = furnished();
    for (home, states) in [(&home, &states), (&Home::new(), &States::new())] {
        let page = page_of(home, states, Lang::De)?;
        let links = page.only("main")?.all("a");
        let mut links = links
            .iter()
            .filter(|link| link.get("href") == Some(serving::NEW_DEVICES));
        let link = links.next().ok_or("no link")?;
        assert_eq!(link.words(), words::NEW_DEVICES.text(Lang::De));
        assert!(links.next().is_none());
    }
    Ok(())
}
