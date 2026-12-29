// SPDX-License-Identifier: Apache-2.0
//! Smoke, gas and water stand above everything on every page.

use crate::html::{self, Element};
use crate::{DEVICE_SIGN_IN, TestResult, furnished, pages};
use cave_home_portal::alarm::{Alarm, Danger};
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::live;
use cave_home_portal::page::{DeviceView, Entry, HomeView, Pages, RoomView};
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::ViewMode;
use cave_home_portal::words::{self, Words};

fn alarm(danger: Danger, name: &str, room: Option<&str>) -> Alarm {
    Alarm {
        danger,
        id: format!("binary_sensor.{}", name.to_lowercase()),
        name: name.to_owned(),
        room: room.map(str::to_owned),
    }
}

/// Every page with devices on it, for a home with these `alarms`.
fn every_page(lang: Lang, alarms: &[Alarm]) -> Result<Vec<Element>, String> {
    let (home, states) = furnished();
    let theme = Theme::default_in(lang);
    let pages = Pages {
        alarms,
        ..pages(&theme, lang)
    };
    let room = home.area("living").ok_or("no room")?;
    let all = [
        pages.home(&HomeView {
            home: &home,
            dashboard: &auto_dashboard(&home, lang),
            states: &states,
            mode: ViewMode::default(),
            has_energy: false,
            device_sign_in: DEVICE_SIGN_IN,
            has_calendars: false,
            lists: &[],
        }),
        pages.room(&RoomView {
            room,
            devices: &home.entities_in("living"),
            states: &states,
            is_empty: false,
        }),
        pages.device(&DeviceView {
            device: &home.entities()[0],
            changed: None,
            others: &[],
            states: &states,
            rooms: home.areas(),
        }),
    ];
    all.iter().map(|page| html::document(page)).collect()
}

/// The first thing on a page.
fn first(page: &Element) -> Result<Element, String> {
    let body = page.only("body")?;
    let first = body.everything().into_iter().find(|one| one.name != "body");
    Ok(first.ok_or("an empty page")?.clone())
}

#[test]
fn a_danger_is_the_first_thing_on_every_page() -> TestResult {
    let says: [(Danger, [Words; 2]); 4] = [
        (Danger::Smoke, [words::SMOKE, words::SMOKE_NEXT]),
        (Danger::Gas, [words::GAS, words::GAS_NEXT]),
        (
            Danger::CarbonMonoxide,
            [words::MONOXIDE, words::MONOXIDE_NEXT],
        ),
        (Danger::Water, [words::WATER, words::WATER_NEXT]),
    ];
    for lang in Lang::ALL {
        for (danger, says) in says {
            let alarms = [
                alarm(danger, "Ding-1", Some("Zimmer-A")),
                alarm(danger, "Ding-2", None),
            ];
            for page in every_page(lang, &alarms)? {
                let place = first(&page)?;
                // A screen reader says it as soon as it comes.
                assert_eq!(place.get("aria-live"), Some("assertive"));
                let [what, next] = says.map(|words| words.text(lang));
                assert_eq!(place.only("strong")?.words(), what);
                let sentences = place.all("p").into_iter().map(Element::words);
                let sentences: Vec<String> = sentences.collect();
                assert_eq!(sentences, ["Ding-1 (Zimmer-A), Ding-2", next]);
                let links = place.all("a").into_iter();
                let links: Vec<_> = links.filter_map(|link| link.get("href")).collect();
                assert_eq!(
                    links,
                    [
                        "/device/binary_sensor.ding-1",
                        "/device/binary_sensor.ding-2"
                    ]
                );
            }
        }
    }
    Ok(())
}

/// Smoke leaves less time than water.
#[test]
fn the_worst_danger_is_first() -> TestResult {
    let alarms = Danger::ALL.map(|danger| alarm(danger, "Ding-1", None));
    let reversed: Vec<Alarm> = alarms.into_iter().rev().collect();
    let expected = [words::SMOKE, words::GAS, words::MONOXIDE, words::WATER];
    let expected = expected.map(|words| words.text(Lang::En));
    for page in every_page(Lang::En, &reversed)? {
        let says = first(&page)?;
        let says = says.all("strong").into_iter().map(Element::words);
        assert_eq!(says.collect::<Vec<_>>(), expected);
    }
    Ok(())
}

/// The place is there, so that the script has something to put it into, and
/// nobody sees it.
#[test]
fn without_a_danger_there_is_an_empty_place() -> TestResult {
    for page in every_page(Lang::En, &[])? {
        let place = first(&page)?;
        assert_eq!(place.get("data-entity"), Some("alarm"));
        assert_eq!(place.words(), "");
        // Itself and what is in it.
        assert_eq!(place.everything().len(), 2);
    }
    Ok(())
}

/// Anybody can open the page for signing in, and it does not say what happens in
/// the home.
#[test]
fn whoever_is_not_signed_in_reads_nothing_of_it() {
    let alarms = [alarm(Danger::Smoke, "Ding-1", None)];
    let theme = Theme::cave_home_default();
    let pages = Pages {
        alarms: &alarms,
        ..pages(&theme, Lang::En)
    };
    let page = pages.sign_in(Entry::First { name: "home" });
    assert!(!page.contains("Ding-1"), "{page}");
    assert!(!page.contains(words::SMOKE.text(Lang::En)), "{page}");
}

#[test]
fn an_open_page_is_told_what_the_next_one_would_show() -> TestResult {
    let theme = Theme::cave_home_default();
    let alarms = [alarm(Danger::Water, "Ding-1", None)];
    for alarms in [&alarms[..], &[]] {
        let pages = Pages {
            alarms,
            ..pages(&theme, Lang::En)
        };
        let event = live::alarm_changed(&pages);
        assert!(event.starts_with("data: {\"entity\":\"alarm\",\"html\":\"<div"));
        let html = html::fragment(&pages.alarm())?;
        for page in every_page(Lang::En, alarms)? {
            assert_eq!(first(&page)?.words(), html.words());
        }
    }
    Ok(())
}
