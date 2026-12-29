// SPDX-License-Identifier: Apache-2.0
//! The page about the energy of the home.

use crate::html::{self, Element};
use crate::{DEVICE_SIGN_IN, States, TestResult, furnished, pages};
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::page::{Column, Energies, HomeView, Part, Time, When};
use cave_home_portal::serving;
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::ViewMode;
use cave_home_portal::words;

/// A day of a house with everything, until three in the afternoon.
fn a_day() -> Energies {
    let columns = (0..24).map(|hour| Column {
        when: When::Hour(hour),
        sun: if (8..15).contains(&hour) { 1.5 } else { 0.0 },
        battery: if hour < 6 { 0.25 } else { 0.0 },
        grid: if hour == 7 { 0.5 } else { 0.0 },
    });
    Energies {
        used: Some(12.5),
        own: Some(0.96),
        cars: Some(4.0),
        sun: Some(20.26),
        from_grid: Some(0.5),
        to_grid: Some(3.0),
        from_battery: Some(1.5),
        to_battery: Some(8.0),
        since: None,
        silent: Vec::new(),
        missing: Vec::new(),
        columns: columns.collect(),
    }
}

/// The last week of a year, in which nobody has heard of the grid.
fn a_week_without_a_meter() -> Energies {
    let columns = (0..7).map(|weekday| Column {
        when: When::Day {
            day: 21 + weekday,
            weekday,
        },
        sun: 0.0,
        battery: 0.0,
        grid: 0.0,
    });
    Energies {
        sun: Some(9.0),
        missing: vec![Part::Grid, Part::Car],
        columns: columns.collect(),
        ..Energies::default()
    }
}

fn page(time: Time, energies: &Energies, lang: Lang) -> Result<Element, String> {
    let theme = Theme::default_in(lang);
    html::document(&pages(&theme, lang).energy(time, energies))
}

pub fn pages_about_energy(lang: Lang) -> Result<Vec<Element>, String> {
    let mut week = a_day();
    week.columns = a_week_without_a_meter().columns;
    for column in &mut week.columns {
        column.sun = 2.0;
    }
    week.since = Some(When::Hour(6));
    week.silent = vec![(Part::Battery, When::Hour(10))];
    let mut alone = a_week_without_a_meter();
    alone.cars = Some(3.0);
    Ok(vec![
        page(Time::Today, &a_day(), lang)?,
        page(Time::Week, &week, lang)?,
        page(Time::Week, &a_week_without_a_meter(), lang)?,
        page(Time::Week, &alone, lang)?,
        page(Time::Month, &Energies::default(), lang)?,
    ])
}

#[test]
fn a_family_reads_what_the_day_was() -> TestResult {
    let page = page(Time::Today, &a_day(), Lang::De)?;
    assert_eq!(page.only("h1")?.words(), "Energie");
    let main = page.only("main")?.words();
    for says in [
        "12,5\u{a0}kWh",
        "96\u{a0}% davon war dein eigener Strom",
        "20,3\u{a0}kWh",
    ] {
        assert!(main.contains(says), "{says} in {main}");
    }
    let names: Vec<String> = page.all("dt").iter().map(|name| name.words()).collect();
    let expected = [
        words::INTO_CAR,
        words::SUN_MADE,
        words::FROM_GRID,
        words::TO_GRID,
        words::FROM_BATTERY,
        words::TO_BATTERY,
    ];
    assert_eq!(names, expected.map(|name| name.text(Lang::De)));
    Ok(())
}

/// Each hour has a column that says what it is, and a line in the table if
/// something was taken in it.
#[test]
fn the_picture_and_the_table_have_every_hour() -> TestResult {
    let page = page(Time::Today, &a_day(), Lang::En)?;
    let columns = page.all("title");
    // The first one is the title of the page.
    assert_eq!(columns.len(), 1 + 24);
    assert_eq!(columns[1].words(), "0:00 · Battery: 0.25\u{a0}kWh");
    assert_eq!(columns[8].words(), "7:00 · Grid: 0.5\u{a0}kWh");
    assert_eq!(columns[24].words(), "23:00");
    let rows = page.only("tbody")?.all("tr").len();
    assert_eq!(rows, 6 + 1 + 7);
    // Nothing is drawn outside of the picture.
    for path in page.all("path") {
        let is_drawn = path
            .get("d")
            .is_some_and(|d| !d.contains("NaN") && !d.contains("inf"));
        assert!(is_drawn, "{path:?}");
    }
    Ok(())
}

#[test]
fn what_is_not_known_is_said_and_not_shown_as_nothing() -> TestResult {
    let page = page(Time::Week, &a_week_without_a_meter(), Lang::Tr)?;
    let main = page.only("main")?.words();
    assert!(main.contains("Bilinmiyor: Şebeke, Araba"), "{main}");
    assert!(main.contains(words::NO_USE.text(Lang::Tr)), "{main}");
    assert!(main.contains("9\u{a0}kWh"), "{main}");
    let about_use = [words::HAS_USED, words::FROM_GRID, words::WHERE_FROM];
    for never in about_use.map(|words| words.text(Lang::Tr)) {
        assert!(!main.contains(never), "{never} in {main}");
    }
    // Without the car the house is known all the same.
    let mut day = a_day();
    (day.cars, day.missing) = (None, vec![Part::Car]);
    let main = self::page(Time::Today, &day, Lang::En)?
        .only("main")?
        .words();
    assert!(main.contains("Not known: Car"), "{main}");
    assert!(!main.contains(words::NO_USE.text(Lang::En)), "{main}");
    let empty = self::page(Time::Today, &Energies::default(), Lang::En)?;
    let says = empty.only("main")?.words();
    assert!(says.contains(words::NOTHING_YET.text(Lang::En)), "{says}");
    Ok(())
}

/// Whoever began on a Wednesday does not read it as the whole week.
#[test]
fn a_time_that_is_not_known_from_its_begin_says_since_when() -> TestResult {
    for (lang, says) in [
        (Lang::En, "Counted since: Wed 23"),
        (Lang::De, "Gezählt seit: Mi 23"),
        (Lang::Tr, "Sayım başlangıcı: Çar 23"),
    ] {
        let mut week = a_week_without_a_meter();
        let main = page(Time::Week, &week, lang)?.only("main")?.words();
        assert!(!main.contains(says), "{main}");
        week.since = Some(When::Day {
            day: 23,
            weekday: 2,
        });
        let main = page(Time::Week, &week, lang)?.only("main")?.words();
        assert!(main.contains(says), "{main}");
    }
    Ok(())
}

/// The home knows until when it was known, and names the part it is about.
#[test]
fn a_part_that_says_nothing_any_more_is_named_with_its_time() -> TestResult {
    let mut day = a_day();
    day.silent = vec![(Part::Sun, When::Hour(10))];
    for (lang, says) in [
        (Lang::En, "Sun: nothing heard since 10:00"),
        (Lang::De, "Sonne: nichts mehr gehört seit 10:00"),
        (Lang::Tr, "Güneş: son haber 10:00"),
    ] {
        let main = page(Time::Today, &day, lang)?.only("main")?.words();
        assert!(main.contains(says), "{main}");
        // What was until then is still there.
        assert!(main.contains(words::HAS_USED.text(lang)), "{main}");
    }
    Ok(())
}

/// Nobody waits an hour for a counter that the home is not to remember.
#[test]
fn a_page_with_nothing_to_show_says_what_is_missing() -> TestResult {
    let nothing = Energies {
        missing: vec![Part::Grid, Part::Sun],
        ..Energies::default()
    };
    let main = page(Time::Today, &nothing, Lang::En)?.only("main")?.words();
    assert!(main.contains("Not known: Grid, Sun"), "{main}");
    assert!(!main.contains(words::NOTHING_YET.text(Lang::En)), "{main}");
    Ok(())
}

/// "Of that" is said after what it is a part of.
#[test]
fn a_car_in_a_house_that_is_not_known_stands_for_itself() -> TestResult {
    let mut week = a_week_without_a_meter();
    (week.missing, week.cars) = (vec![Part::Grid], Some(3.0));
    let page = page(Time::Week, &week, Lang::En)?;
    let names: Vec<String> = page.all("dt").iter().map(|name| name.words()).collect();
    assert_eq!(names, ["Made by the sun", "Into the car"]);
    Ok(())
}

/// On a narrow phone a cell has room for a number and for nothing more.
#[test]
fn the_unit_is_said_once_for_the_whole_table() -> TestResult {
    let page = page(Time::Today, &a_day(), Lang::De)?;
    let table = page.only("table")?;
    assert_eq!(table.only("caption")?.words(), "kWh");
    let cells = table.all("td");
    assert_eq!(cells[1].words(), "0,25");
    assert!(cells.iter().all(|cell| !cell.words().contains("kWh")));
    Ok(())
}

#[test]
fn a_link_leads_to_each_time_and_one_of_them_is_here() -> TestResult {
    for time in Time::ALL {
        let page = page(time, &a_day(), Lang::En)?;
        let links = page.only("main")?.all("a");
        let paths: Vec<_> = links.iter().filter_map(|link| link.get("href")).collect();
        assert_eq!(paths, Time::ALL.map(Time::path));
        let here = links
            .iter()
            .filter(|link| link.get("aria-current").is_some());
        let here: Vec<_> = here.filter_map(|link| link.get("href")).collect();
        assert_eq!(here, [time.path()]);
        assert_eq!(Time::of(time.path()), Some(time));
    }
    assert_eq!(Time::of("/energy/year"), None);
    Ok(())
}

#[test]
fn the_home_leads_there_if_it_has_such_a_page() -> TestResult {
    let (home, _) = furnished();
    let theme = Theme::default_in(Lang::Tr);
    for has_energy in [false, true] {
        let page = html::document(&pages(&theme, Lang::Tr).home(&HomeView {
            home: &home,
            dashboard: &auto_dashboard(&home, Lang::Tr),
            states: &States::new(),
            mode: ViewMode::default(),
            has_energy,
            device_sign_in: DEVICE_SIGN_IN,
            has_calendars: false,
            lists: &[],
        }))?;
        let links = page.all("a");
        let is_there = links
            .iter()
            .any(|link| link.get("href") == Some(serving::ENERGY));
        assert_eq!(is_there, has_energy);
    }
    Ok(())
}
