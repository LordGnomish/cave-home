// SPDX-License-Identifier: Apache-2.0
//! The page with what is in the calendars for the next days.

use crate::html::{self, Element};
use crate::{DEVICE_SIGN_IN, States, TestResult, furnished, pages};
use cave_home_portal::area::Home;
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::page::{Day, DaysView, HomeView, Planned};
use cave_home_portal::serving;
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::ViewMode;
use cave_home_portal::words;

/// Something on one day. The names belong to no language.
pub fn planned(name: &str, from: Option<(u8, u8)>, until: Option<(u8, u8)>) -> Planned {
    Planned {
        from,
        until,
        name: name.to_owned(),
        place: None,
        calendar: None,
        is_certain: true,
    }
}

/// Three days with every kind of entry, from Thursday 24 December on.
pub fn some_days() -> Vec<Day> {
    let placed = Planned {
        place: Some("Zimmer-A".to_owned()),
        calendar: Some("Ding-9".to_owned()),
        is_certain: false,
        ..planned("Ding-2", Some((9, 5)), Some((10, 30)))
    };
    let day = |days_ahead, weekday, day, month, entries| Day {
        days_ahead,
        weekday,
        day,
        month,
        entries,
    };
    vec![
        day(0, 4, 24, 12, vec![planned("Ding-1", None, None), placed]),
        day(1, 5, 25, 12, vec![planned("Ding-3", Some((22, 0)), None)]),
        day(
            8,
            5,
            1,
            1,
            vec![
                planned("Ding-4", None, Some((2, 0))),
                planned("Ding-5", Some((7, 0)), Some((7, 0))),
            ],
        ),
    ]
}

pub fn page_of_days(view: &DaysView<'_>, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::document(&pages(&theme, lang).days(view))
}

const fn all(days: &[Day]) -> DaysView<'_> {
    DaysView {
        days,
        silent: &[],
        is_all: true,
    }
}

/// The words of every element `name` of `page`.
fn each(page: &Element, name: &str) -> Vec<String> {
    page.all(name).into_iter().map(Element::words).collect()
}

#[test]
fn each_day_has_a_heading_that_says_which_one_it_is() -> TestResult {
    let days = some_days();
    for (lang, title, expected) in [
        (
            Lang::En,
            "The next days",
            [
                "Today · Thursday, 24 December",
                "Tomorrow · Friday, 25 December",
                "Friday, 1 January",
            ],
        ),
        (
            Lang::De,
            "Die nächsten Tage",
            [
                "Heute · Donnerstag, 24. Dezember",
                "Morgen · Freitag, 25. Dezember",
                "Freitag, 1. Januar",
            ],
        ),
        (
            Lang::Tr,
            "Önümüzdeki günler",
            [
                "Bugün · 24 Aralık Perşembe",
                "Yarın · 25 Aralık Cuma",
                "1 Ocak Cuma",
            ],
        ),
    ] {
        let page = page_of_days(&all(&days), lang)?;
        assert_eq!(page.only("h1")?.words(), title);
        assert_eq!(each(&page, "h2"), expected);
    }
    Ok(())
}

/// An event that goes over midnight is on each of its days, with what is of it
/// on that day.
#[test]
fn an_entry_says_when_it_is() -> TestResult {
    let days = some_days();
    for (lang, expected) in [
        (
            Lang::En,
            [
                "all day",
                "9:05 – 10:30",
                "from 22:00",
                "until 2:00",
                "7:00",
            ],
        ),
        (
            Lang::De,
            ["ganztägig", "9:05 – 10:30", "ab 22:00", "bis 2:00", "7:00"],
        ),
        (
            Lang::Tr,
            [
                "bütün gün",
                "9:05 – 10:30",
                "başlangıç 22:00",
                "bitiş 2:00",
                "7:00",
            ],
        ),
    ] {
        let page = page_of_days(&all(&days), lang)?;
        let times: Vec<_> = page
            .all_with_class("when")
            .into_iter()
            .map(Element::words)
            .collect();
        assert_eq!(times, expected);
        assert_eq!(
            each(&page, "h3"),
            ["Ding-1", "Ding-2", "Ding-3", "Ding-4", "Ding-5"]
        );
    }
    Ok(())
}

#[test]
fn an_entry_says_where_it_is_and_in_which_calendar() -> TestResult {
    let page = page_of_days(&all(&some_days()), Lang::En)?;
    let entries = page.all("li");
    let second = entries.get(1).ok_or("no second entry")?;
    let about: Vec<_> = second.all("p").into_iter().map(Element::words).collect();
    assert_eq!(
        about,
        ["9:05 – 10:30", "Zimmer-A", "Ding-9", "not certain yet"]
    );
    let first = entries.first().ok_or("no entry")?;
    assert_eq!(first.all("p").len(), 1, "it says nothing more than when");
    Ok(())
}

/// Somebody else may have written it: an invitation, a calendar on the internet.
#[test]
fn an_entry_is_a_text_and_nothing_else() -> TestResult {
    let name = "<b>1</b> & \"2\"";
    let entry = Planned {
        place: Some("<i>3</i>".to_owned()),
        calendar: Some("<u>4</u>".to_owned()),
        ..planned(name, None, None)
    };
    let days = [Day {
        days_ahead: 0,
        weekday: 1,
        day: 4,
        month: 1,
        entries: vec![entry, planned(" \n", None, None)],
    }];
    let page = page_of_days(&all(&days), Lang::En)?;
    assert_eq!(each(&page, "h3"), [name, "No title"]);
    for tag in ["b", "i", "u"] {
        assert_eq!(page.all(tag).len(), 0, "{tag}");
    }
    Ok(())
}

#[test]
fn a_page_without_an_entry_says_so() -> TestResult {
    for lang in Lang::ALL {
        let page = page_of_days(&all(&[]), lang)?;
        let says = page.only("main")?.words();
        assert!(says.contains(words::NOTHING_PLANNED.text(lang)), "{says}");
        let page = page_of_days(&all(&some_days()), lang)?;
        let says = page.only("main")?.words();
        assert!(!says.contains(words::NOTHING_PLANNED.text(lang)), "{says}");
    }
    Ok(())
}

/// Nobody takes a calendar that could not be read for an empty one.
#[test]
fn a_calendar_that_does_not_answer_is_named() -> TestResult {
    let silent = ["Ding-7".to_owned(), "Ding-8".to_owned()];
    let view = DaysView {
        days: &[],
        silent: &silent,
        is_all: true,
    };
    let page = page_of_days(&view, Lang::En)?;
    let says: Vec<_> = page
        .all_with_class("missing")
        .into_iter()
        .map(Element::words)
        .collect();
    assert_eq!(
        says,
        [
            "Ding-7 cannot be reached right now. Its entries are missing here.",
            "Ding-8 cannot be reached right now. Its entries are missing here."
        ]
    );
    // A name from right to left does not turn the sentence around.
    assert_eq!(each(&page, "bdi"), silent);
    let says = page.only("main")?.words();
    assert!(!says.contains(words::NOTHING_PLANNED.text(Lang::En)));
    Ok(())
}

#[test]
fn a_page_that_is_too_short_for_everything_says_so() -> TestResult {
    let days = some_days();
    for (is_all, expected) in [(true, false), (false, true)] {
        let view = DaysView {
            is_all,
            ..all(&days)
        };
        for lang in Lang::ALL {
            let says = page_of_days(&view, lang)?.only("main")?.words();
            assert_eq!(says.contains(words::MORE_PLANNED.text(lang)), expected);
        }
    }
    Ok(())
}

/// It has no script: it stays as it was when somebody opened it, and says so.
#[test]
fn the_page_stands_still_and_leads_home() -> TestResult {
    let page = page_of_days(&all(&some_days()), Lang::En)?;
    assert_eq!(page.all("script").len(), 0);
    let says = page.only("footer")?.words();
    assert_eq!(says, words::STANDS_STILL.text(Lang::En));
    let back = page.only("a")?;
    assert_eq!(back.get("href"), Some(serving::HOME));
    Ok(())
}

#[test]
fn a_home_with_a_calendar_has_the_way_to_the_page() -> TestResult {
    let theme = Theme::default_in(Lang::En);
    let (home, states) = furnished();
    for (home, states) in [(&home, &states), (&Home::new(), &States::new())] {
        for has_calendars in [true, false] {
            let page = pages(&theme, Lang::En).home(&HomeView {
                home,
                dashboard: &auto_dashboard(home, Lang::En),
                states,
                mode: ViewMode::default(),
                has_energy: false,
                device_sign_in: DEVICE_SIGN_IN,
                has_calendars,
                lists: &[],
            });
            let page = html::document(&page)?;
            let links: Vec<_> = page
                .all("a")
                .into_iter()
                .filter(|link| link.get("href") == Some(serving::DAYS))
                .map(Element::words)
                .collect();
            let expected: &[&str] = if has_calendars {
                &["The next days"]
            } else {
                &[]
            };
            assert_eq!(links, expected);
        }
    }
    Ok(())
}
