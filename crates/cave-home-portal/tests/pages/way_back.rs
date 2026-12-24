// SPDX-License-Identifier: Apache-2.0
//! Somebody has sent a form that has led to nothing. The browser is back on the
//! page the form is from, and the page says why.

use crate::html::{self, Element};
use crate::serving::script;
use crate::{DEVICE_SIGN_IN, States, TestResult, furnished, pages};
use cave_home_portal::area::Home;
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::page::{DeviceView, HomeView, Pages, Problem, RoomView};
use cave_home_portal::serving;
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::ViewMode;
use cave_home_portal::words;

/// Every page with a form that can lead to nothing, for somebody whose form has
/// been `refused`: two homes, a room, a device and signing out.
fn pages_after(refused: Option<Problem>, lang: Lang) -> Result<Vec<Element>, String> {
    let (home, states) = furnished();
    let theme = Theme::default_in(lang);
    let pages = Pages {
        refused,
        ..pages(&theme, lang)
    };
    let of_the_home = |home: &Home, states: &States| {
        pages.home(&HomeView {
            home,
            dashboard: &auto_dashboard(home, lang),
            states,
            mode: ViewMode::default(),
            has_energy: false,
            device_sign_in: DEVICE_SIGN_IN,
            has_calendars: false,
            lists: &[],
        })
    };
    let room = home.area("living").ok_or("no room")?;
    let device = home.entities().first().ok_or("no device")?;
    let documents = [
        of_the_home(&home, &states),
        of_the_home(&Home::new(), &States::new()),
        pages.room(&RoomView {
            room,
            devices: &home.entities_in(&room.id),
            states: &states,
            is_empty: false,
        }),
        pages.device(&DeviceView {
            device,
            changed: None,
            others: &[],
            states: &states,
            rooms: home.areas(),
        }),
        pages.sign_out(),
    ];
    documents.iter().map(|page| html::document(page)).collect()
}

/// What a screen reader says as soon as the page is there.
fn messages(page: &Element) -> Vec<String> {
    let mut all = page.everything();
    all.retain(|one| one.get("role") == Some("alert"));
    all.into_iter().map(Element::words).collect()
}

/// It begins like the page about the same problem, and says what to do here:
/// nobody has to go back to where they are.
#[test]
fn a_page_says_why_a_form_has_led_to_nothing() -> TestResult {
    let leads_away = ["Go back", "zurück", "dön ", "dön."];
    for lang in Lang::ALL {
        let theme = Theme::default_in(lang);
        for problem in Problem::ALL {
            if problem == Problem::NoPage {
                // There is no form for it.
                continue;
            }
            let about = html::document(&pages(&theme, lang).problem(problem))?;
            let what = about.only("h1")?.words();
            let usual = about.all_with_class("next");
            let usual = usual.first().ok_or("no next step")?.words();
            let next = match problem {
                Problem::OldPage => words::OLD_PAGE_AGAIN.text(lang),
                Problem::NoDevice => words::NO_DEVICE_AGAIN.text(lang),
                Problem::NoRoom => words::OTHER_ROOM_NEXT.text(lang),
                Problem::AskFirst => words::ANSWER_FIRST.text(lang),
                _ => &usual,
            };
            for words in leads_away {
                assert!(!next.contains(words), "{next:?}");
            }
            for page in pages_after(Some(problem), lang)? {
                assert_eq!(messages(&page), [format!("{what}. {next}")]);
            }
        }
        for page in pages_after(None, lang)? {
            assert_eq!(messages(&page), [""; 0]);
        }
    }
    Ok(())
}

/// Whoever has written a name that a room cannot have is at the form again, and
/// need not open it once more.
#[test]
fn the_form_for_a_name_is_open_when_the_name_cannot_be_used() -> TestResult {
    for problem in Problem::ALL.map(Some).into_iter().chain([None]) {
        let is_about_a_name = matches!(
            problem,
            Some(Problem::NoRoom | Problem::RoomExists | Problem::RoomWithoutName)
        );
        assert_eq!(
            problem.and_then(Problem::place) == Some(serving::NAMES),
            is_about_a_name,
            "{problem:?}"
        );
        let mut forms = 0;
        for page in pages_after(problem, Lang::En)? {
            let Some(names) = page.by_id(serving::NAMES) else {
                continue;
            };
            assert_eq!(names.name, "details");
            assert_eq!(names.get("open").is_some(), is_about_a_name, "{problem:?}");
            forms += 1;
        }
        // That of the room and that of the device.
        assert_eq!(forms, 2);
    }
    Ok(())
}

/// The script puts its own notices into the same place, and they go away after
/// a while.
#[test]
fn a_notice_that_comes_with_the_page_goes_like_any_other() -> TestResult {
    let script = script()?;
    let seconds = |before: &str| {
        let (_, rest) = script.split_once(before)?;
        rest.split_once(')').map(|(seconds, _)| seconds)
    };
    let of_the_page = seconds("if (notice.textContent) show(notice.textContent, ");
    assert!(of_the_page.is_some());
    assert_eq!(of_the_page, seconds("\"lost\") show(text, "));
    Ok(())
}
