// SPDX-License-Identifier: Apache-2.0
//! The page of a list: what to buy, what to do.

use crate::html::{self, Element};
use crate::{DEVICE_SIGN_IN, FORM_TOKEN, States, TestResult, pages};
use cave_home_portal::area::Home;
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::moment::Moment;
use cave_home_portal::page::{Due, HomeView, ListEntry, ListLink, ListView, Pages, Problem};
use cave_home_portal::serving::{self, LONGEST_ENTRY, ListWish, field};
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::ViewMode;
use cave_home_portal::words;

fn entry(id: &str, name: &str, is_done: bool) -> ListEntry {
    ListEntry {
        id: id.to_owned(),
        name: name.to_owned(),
        about: None,
        due: None,
        is_done,
    }
}

/// Two that are left, one of them with all there is to say, and one that is done.
pub fn some_entries() -> Vec<ListEntry> {
    let tomorrow = Moment {
        days_ago: -1,
        year: 2026,
        month: 12,
        day: 25,
        hour: 9,
        minute: 30,
    };
    vec![
        ListEntry {
            about: Some("Zimmer-A".to_owned()),
            due: Some(Due::Time(tomorrow)),
            ..entry("id-1", "Ding-1", false)
        },
        entry("id-2", "Ding-2", false),
        entry("id-3", "Ding-3", true),
    ]
}

pub fn page_of_a_list(entries: Option<&[ListEntry]>, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::document(&pages(&theme, lang).list_page(&view(entries)))
}

const fn view(entries: Option<&[ListEntry]>) -> ListView<'_> {
    ListView {
        id: "shopping",
        name: "Ding-9",
        entries,
        is_all: false,
    }
}

/// What each form of `page` sends, without what somebody types.
fn sent(page: &Element) -> Vec<Vec<(String, String)>> {
    let text = |value: Option<&str>| value.unwrap_or_default().to_owned();
    let forms = page.all("form").into_iter();
    forms
        .map(|form| {
            assert_eq!(form.get("method"), Some("post"));
            assert_eq!(form.get("action"), Some("/list/shopping"));
            let hidden = form.all("input").into_iter();
            let hidden = hidden.filter(|input| input.get("type") == Some("hidden"));
            hidden
                .map(|input| (text(input.get("name")), text(input.get("value"))))
                .collect()
        })
        .collect()
}

/// Without a script: whatever somebody can do is a form.
#[test]
fn somebody_can_add_tick_off_and_remove() -> TestResult {
    let entries = some_entries();
    for lang in Lang::ALL {
        let page = page_of_a_list(Some(&entries), lang)?;
        assert_eq!(page.only("h1")?.words(), "Ding-9");
        assert_eq!(page.all("script").len(), 0);
        let form = |wish: ListWish, id: Option<&str>| {
            let mut fields = vec![(field::ACTION.to_owned(), wish.word().to_owned())];
            fields.extend(id.map(|id| (field::ENTRY.to_owned(), id.to_owned())));
            fields.push((field::TOKEN.to_owned(), FORM_TOKEN.to_owned()));
            fields
        };
        let expected = [
            form(ListWish::Add, None),
            form(ListWish::TickOff, Some("id-1")),
            form(ListWish::Remove, Some("id-1")),
            form(ListWish::TickOff, Some("id-2")),
            form(ListWish::Remove, Some("id-2")),
            form(ListWish::PutBack, Some("id-3")),
            form(ListWish::Remove, Some("id-3")),
            form(ListWish::RemoveDone, None),
        ];
        assert_eq!(sent(&page), expected);
        let field = page.by_id(field::NAME).ok_or("no field")?;
        assert_eq!(field.get("name"), Some(field::NAME));
        assert_eq!(field.get("required"), Some(""));
        assert_eq!(field.get("maxlength"), Some(&*LONGEST_ENTRY.to_string()));
    }
    Ok(())
}

/// A button says what it does with which entry, also to somebody who hears it.
#[test]
fn every_button_names_its_entry() -> TestResult {
    let page = page_of_a_list(Some(&some_entries()), Lang::En)?;
    let label = |button: &Element| {
        let unseen = button.all_with_class("unseen");
        unseen
            .first()
            .map_or_else(|| button.words(), |one| one.words())
    };
    let labels: Vec<_> = page.all("button").into_iter().map(label).collect();
    assert_eq!(
        labels,
        [
            "Add",
            "Tick off Ding-1",
            "Remove Ding-1",
            "Tick off Ding-2",
            "Remove Ding-2",
            "Put Ding-3 back on the list",
            "Remove Ding-3",
            "Remove everything that is done",
        ]
    );
    // What stands below the name is a part of the button, for the ear as well.
    let first = page.all_with_class("tick");
    let first = first.first().ok_or("no button")?;
    assert_eq!(first.get("aria-label"), None);
    let more: Vec<_> = first
        .all_with_class("more")
        .into_iter()
        .map(Element::words)
        .collect();
    assert_eq!(more, ["by tomorrow, 9:30", "Zimmer-A"]);
    Ok(())
}

#[test]
fn an_entry_says_until_when_and_what_else() -> TestResult {
    let moment = |days_ago| Moment {
        days_ago,
        year: 2026,
        month: 12,
        day: 4,
        hour: 9,
        minute: 0,
    };
    for (due, expected) in [
        (
            Due::Day(moment(0)),
            ["by today", "bis heute", "en geç bugün"],
        ),
        (
            Due::Day(moment(1)),
            ["by yesterday", "bis gestern", "en geç dün"],
        ),
        (
            Due::Day(moment(9)),
            ["by 4 December", "bis 4. Dezember", "en geç 4 Aralık"],
        ),
        (Due::Time(moment(0)), ["by 9:00", "bis 9:00", "en geç 9:00"]),
        (
            Due::Time(moment(-1)),
            [
                "by tomorrow, 9:00",
                "bis morgen, 9:00",
                "en geç yarın, 9:00",
            ],
        ),
    ] {
        for (lang, expected) in [Lang::En, Lang::De, Lang::Tr].into_iter().zip(expected) {
            let one = ListEntry {
                about: Some("<b>1</b>".to_owned()),
                due: Some(due),
                ..entry("1", "Ding-1", false)
            };
            let page = page_of_a_list(Some(&[one]), lang)?;
            let about: Vec<_> = page
                .all_with_class("more")
                .into_iter()
                .map(Element::words)
                .collect();
            assert_eq!(about, [expected, "<b>1</b>"]);
        }
    }
    Ok(())
}

#[test]
fn a_list_can_be_empty_or_out_of_reach() -> TestResult {
    for lang in Lang::ALL {
        let page = page_of_a_list(Some(&[]), lang)?;
        let says = page.only("main")?.words();
        assert!(
            says.contains(words::NOTHING_ON_THE_LIST.text(lang)),
            "{says}"
        );
        assert_eq!(page.all("form").len(), 1, "somebody can add something");
        // Everything is done: there is nothing left, and nothing is lost.
        let page = page_of_a_list(Some(&[entry("1", "Ding-1", true)]), lang)?;
        let says = page.only("main")?.words();
        assert!(
            says.contains(words::NOTHING_ON_THE_LIST.text(lang)),
            "{says}"
        );
        assert!(says.contains("Ding-1"), "{says}");

        let page = page_of_a_list(None, lang)?;
        let says = page.only("main")?.words();
        assert!(says.contains(words::SILENT_LIST.text(lang)), "{says}");
        assert_eq!(page.all("form").len(), 0);
    }
    Ok(())
}

#[test]
fn a_list_that_is_too_long_for_a_page_says_so() -> TestResult {
    let theme = Theme::default_in(Lang::En);
    let entries = some_entries();
    for is_all in [true, false] {
        let view = ListView {
            is_all,
            ..view(Some(&entries))
        };
        let page = html::document(&pages(&theme, Lang::En).list_page(&view))?;
        let says = page.only("main")?.words();
        assert_eq!(
            says.contains(words::MORE_ON_THE_LIST.text(Lang::En)),
            !is_all
        );
    }
    Ok(())
}

/// The form before has led to nothing.
#[test]
fn the_page_says_why_nothing_has_changed() -> TestResult {
    let theme = Theme::default_in(Lang::En);
    let refused = Some(Problem::OldPage);
    let pages = Pages {
        refused,
        ..pages(&theme, Lang::En)
    };
    let page = html::document(&pages.list_page(&view(Some(&[]))))?;
    let mut said = page.everything();
    said.retain(|one| one.get("role") == Some("alert"));
    let said: Vec<_> = said.into_iter().map(Element::words).collect();
    let next = words::OLD_PAGE_AGAIN.text(Lang::En);
    assert_eq!(
        said,
        [format!("{}. {next}", words::OLD_PAGE.text(Lang::En))]
    );
    Ok(())
}

#[test]
fn the_home_has_the_way_to_each_list() -> TestResult {
    let theme = Theme::default_in(Lang::En);
    let link = |id: &str, name: &str| ListLink {
        id: id.to_owned(),
        name: name.to_owned(),
    };
    let lists = [link("shopping", "Ding-1"), link("jobs", "<b>")];
    for has_calendars in [true, false] {
        let page = pages(&theme, Lang::En).home(&HomeView {
            home: &Home::new(),
            dashboard: &auto_dashboard(&Home::new(), Lang::En),
            states: &States::new(),
            mode: ViewMode::default(),
            device_sign_in: DEVICE_SIGN_IN,
            has_energy: false,
            has_calendars,
            lists: &lists,
        });
        let page = html::document(&page)?;
        let links: Vec<_> = page
            .only("nav")?
            .all("a")
            .into_iter()
            .map(|a| (a.get("href").unwrap_or_default().to_owned(), a.words()))
            .collect();
        let mut expected = vec![
            ("/list/shopping".to_owned(), "Ding-1".to_owned()),
            ("/list/jobs".to_owned(), "<b>".to_owned()),
        ];
        if has_calendars {
            expected.insert(0, (serving::DAYS.to_owned(), "The next days".to_owned()));
        }
        assert_eq!(links, expected);
    }
    Ok(())
}

#[test]
fn the_address_of_a_list_has_its_id() {
    assert_eq!(serving::list_at("shopping"), "/list/shopping");
    for (path, expected) in [
        ("/list/shopping", Some("shopping")),
        ("/list/things_2", Some("things_2")),
        ("/list/", None),
        ("/list", None),
        ("/list/a/b", None),
        ("/list/a%20b", None),
        ("/list/todo.a", None),
        ("/room/a", None),
    ] {
        assert_eq!(serving::list_of(path), expected, "{path}");
    }
    for wish in ListWish::ALL {
        assert_eq!(ListWish::from_word(wish.word()), Some(wish));
    }
    assert_eq!(ListWish::from_word("here"), None);
}
