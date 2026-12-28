// SPDX-License-Identifier: Apache-2.0
//! What a device has done: the drawing, its sentence and its table.

use crate::html::{self, Element};
use crate::{TestResult, pages};
use cave_home_portal::area::{Domain, Entity};
use cave_home_portal::label::Lang;
use cave_home_portal::moment::Moment;
use cave_home_portal::page::{DeviceView, PastView};
use cave_home_portal::past::{On, Part, Piece, Point, Range, Recent, Span, Wanted, is_on, wanted};
use cave_home_portal::serving::{Address, PAST};
use cave_home_portal::theme::Theme;
use cave_home_portal::viewmodel::EntityState;
use std::collections::HashMap;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// Midnight at the beginning of 24 December 2026, a Thursday. The home of these
/// tests goes by UTC.
const TODAY: i64 = 20_811 * DAY;
const NOW: i64 = TODAY + 13 * HOUR + 10 * MINUTE;

/// The clock of this home, which knows November and December.
fn when(at: i64) -> Moment {
    let number = |value: i64| u8::try_from(value).unwrap_or(0);
    let days_ago = (TODAY + DAY - 1 - at).div_euclid(DAY);
    let (month, day) = match 24 - days_ago {
        day @ 1.. => (12, day),
        day => (11, 30 + day),
    };
    let time = at.rem_euclid(DAY);
    Moment {
        days_ago,
        year: 2026,
        month,
        day: number(day),
        hour: number(time / HOUR),
        minute: number(time % HOUR / MINUTE),
    }
}

/// The hours or days of a time, with nothing in them.
fn parts(span: Span) -> Vec<Part> {
    let (count, length, last) = match span {
        Span::Day => (24, HOUR, TODAY + 13 * HOUR),
        Span::Week => (7, DAY, TODAY),
        Span::Month => (30, DAY, TODAY),
    };
    let part = |number: i64| Part {
        from: last - number * length,
        to: last - (number - 1) * length,
        number: None,
        growth: None,
        on: None,
    };
    (0..count).rev().map(part).collect()
}

fn recent(span: Span) -> Recent {
    Recent {
        parts: parts(span),
        to: NOW,
        ..Recent::default()
    }
}

const fn exactly(value: f64) -> Range {
    Range {
        mean: value,
        smallest: value,
        largest: value,
    }
}

const fn on(minutes: i64, times: u32) -> On {
    let lasted = minutes * MINUTE;
    On { times, lasted }
}

/// A thermometer that was away for an hour.
fn thermometer(span: Span) -> Recent {
    let mut recent = recent(span);
    recent.unit = Some("°C".to_owned());
    let first = recent.parts[0].from;
    let step = (NOW - first) / 10;
    let known = |mean| Range {
        mean,
        smallest: mean - 0.5,
        largest: mean + 0.5,
    };
    if span != Span::Day {
        recent.step = step;
    }
    let values = [Some(19.0), Some(20.0), None, Some(22.5), Some(21.0)];
    for (at, value) in (0..).zip(values) {
        let value = value.map(if span == Span::Day { exactly } else { known });
        recent.line.push(Point {
            at: first + at * step,
            value,
        });
    }
    recent.parts[1].number = Some(known(19.5));
    recent
}

/// A door that was opened three times, and is open.
fn door() -> Recent {
    let mut recent = recent(Span::Day);
    let first = recent.parts[0].from;
    let piece = |from, to, is_on| Piece { from, to, is_on };
    let morning = TODAY + 7 * HOUR + 42 * MINUTE;
    recent.pieces = vec![
        piece(first, first + 90 * MINUTE, true),
        piece(first + 90 * MINUTE, morning, false),
        piece(morning, morning + 20_000, true),
        piece(morning + 3 * HOUR, NOW - HOUR, false),
        piece(NOW - HOUR, NOW, true),
    ];
    recent.parts[0].on = Some(on(60, 0));
    recent.parts[1].on = Some(on(30, 0));
    recent.parts[16].on = Some(On {
        times: 1,
        lasted: 20_000,
    });
    recent.parts[22].on = Some(on(50, 1));
    recent.parts[23].on = Some(on(10, 0));
    recent
}

fn lamp(span: Span) -> Recent {
    let mut recent = recent(span);
    for part in &mut recent.parts[1..] {
        part.on = Some(on(200, 4));
    }
    recent.parts[3].on = Some(on(0, 0));
    recent
}

fn meter() -> Recent {
    let mut recent = recent(Span::Week);
    recent.unit = Some("kWh".to_owned());
    recent.line = vec![Point {
        at: TODAY,
        value: Some(exactly(912.0)),
    }];
    for (part, growth) in recent.parts.iter_mut().zip([4.0, 2.5, 0.0, 1.5]) {
        part.growth = Some(growth);
    }
    recent
}

/// The page of a device that has done this.
fn page(
    (domain, class): (Domain, &str),
    span: Span,
    recent: Option<&Recent>,
    lang: Lang,
) -> Result<Element, String> {
    let device = Entity::new("a.b c", "Ding-1", domain, None::<String>);
    let state = match domain {
        Domain::Sensor => EntityState::on_off("")
            .with_number("value", 21.0)
            .with_string("unit", "°C"),
        _ => EntityState::on_off("on").with_string("device_class", class),
    };
    let theme = Theme::default_in(lang);
    let past = PastView {
        span,
        recent,
        when: &when,
    };
    html::document(&pages(&theme, lang).device(&DeviceView {
        device: &device,
        changed: None,
        past: Some(past),
        others: &[],
        states: &HashMap::from([(device.id.clone(), state)]),
        rooms: &[],
    }))
}

/// A page with each kind of drawing, and those without one.
pub fn pages_with_a_past(lang: Lang) -> Result<Vec<Element>, String> {
    let sensor = (Domain::Sensor, "");
    let door_sensor = (Domain::BinarySensor, "door");
    let light = (Domain::Light, "");
    let mut rough = door();
    rough.is_rough = true;
    [
        (sensor, Span::Day, Some(thermometer(Span::Day))),
        (sensor, Span::Week, Some(thermometer(Span::Week))),
        (sensor, Span::Month, Some(thermometer(Span::Month))),
        (sensor, Span::Week, Some(meter())),
        (door_sensor, Span::Day, Some(door())),
        (door_sensor, Span::Day, Some(rough)),
        (light, Span::Week, Some(lamp(Span::Week))),
        (light, Span::Month, Some(lamp(Span::Month))),
        (light, Span::Day, Some(recent(Span::Day))),
        (light, Span::Day, None),
    ]
    .iter()
    .map(|(kind, span, recent)| page(*kind, *span, recent.as_ref(), lang))
    .collect()
}

/// The rows of the table, each as its words.
fn rows(page: &Element) -> Result<Vec<Vec<String>>, String> {
    let row = |row: &&Element| row.elements().map(Element::words).collect();
    Ok(page.only("table")?.all("tr").iter().map(row).collect())
}

fn past(page: &Element) -> Result<&Element, String> {
    page.by_id(PAST).ok_or_else(|| "no past".to_owned())
}

#[test]
fn the_page_leads_to_a_longer_time() -> TestResult {
    let page = page((Domain::Light, ""), Span::Week, None, Lang::En)?;
    let links = past(&page)?.all("a");
    let links: Vec<_> = links
        .iter()
        .map(|a| (a.words(), a.get("href"), a.get("aria-current").is_some()))
        .collect();
    let expected = [
        ("Last day", "/device/a.b%20c#past", false),
        ("Last week", "/device/a.b%20c?past=week#past", true),
        ("Last month", "/device/a.b%20c?past=month#past", false),
    ];
    let expected = expected.map(|(says, to, is_here)| (says.to_owned(), Some(to), is_here));
    assert_eq!(links, expected);
    let says = past(&page)?.only("p")?.words();
    assert_eq!(says, "Your home is busy. Try it again in a moment.");
    for (query, span) in [
        (None, Span::Day),
        (Some("past=day"), Span::Day),
        (Some("past=week"), Span::Week),
        (Some("past=month"), Span::Month),
        (Some("past=year"), Span::Day),
        (Some("week"), Span::Day),
        (Some(""), Span::Day),
    ] {
        assert_eq!(Address::past_of(query), span, "{query:?}");
    }
    Ok(())
}

#[test]
fn a_page_without_a_past_has_no_word_about_it() -> TestResult {
    let page = crate::page_of_a_device(Domain::Light, None, Lang::En)?;
    assert_eq!(page.by_id(PAST), None);
    Ok(())
}

#[test]
fn a_number_has_a_line_with_a_gap_and_its_numbers() -> TestResult {
    let recent = thermometer(Span::Day);
    let page = page((Domain::Sensor, ""), Span::Day, Some(&recent), Lang::De)?;
    let past = past(&page)?;
    let facts = past.all_with_class("facts")[0].words();
    assert_eq!(facts, "Niedrigster Wert: 19 °C · Höchster Wert: 22,5 °C");
    let lines = past.all_with_class("line");
    // Nothing is drawn where nothing was known.
    assert_eq!(lines.len(), 2);
    let path = lines[0].get("d").ok_or("no path")?;
    // It goes along 19 degrees, up at once, and along 20.
    assert_eq!(path.matches(['M', 'L']).count(), 4, "{path}");
    assert_eq!(past.all_with_class("band").len(), 0);
    let expected = [
        vec!["Wann", "Durchschnitt", "Niedrigster Wert", "Höchster Wert"],
        vec!["15:00", "19,5 °C", "19 °C", "20 °C"],
    ];
    assert_eq!(rows(&page)?, expected);
    // The hours below it.
    let times: Vec<String> = past
        .all_with_class("time")
        .iter()
        .map(|t| t.words())
        .collect();
    assert_eq!(times, ["18:00", "0:00", "6:00", "12:00"]);
    Ok(())
}

#[test]
fn an_average_shows_how_far_the_number_went() -> TestResult {
    let recent = thermometer(Span::Week);
    let page = page((Domain::Sensor, ""), Span::Week, Some(&recent), Lang::Tr)?;
    let past = past(&page)?;
    assert_eq!(past.all_with_class("band").len(), 2);
    let facts = past.all_with_class("facts")[0].words();
    assert_eq!(facts, "En düşük: 18,5 °C · En yüksek: 23 °C");
    let days: Vec<String> = past
        .all_with_class("time")
        .iter()
        .map(|t| t.words())
        .collect();
    assert_eq!(days, ["Cum", "Cmt", "Paz", "Pzt", "Sal", "Çar", "Per"]);
    assert_eq!(rows(&page)?[1][0], "Cmt, 19 Aralık");
    Ok(())
}

#[test]
fn a_meter_has_a_column_for_each_day() -> TestResult {
    let page = page((Domain::Sensor, ""), Span::Week, Some(&meter()), Lang::En)?;
    let past = past(&page)?;
    assert_eq!(past.all_with_class("facts")[0].words(), "Altogether: 8 kWh");
    let columns = past.all("rect");
    let heights: Vec<_> = columns.iter().filter_map(|one| one.get("height")).collect();
    // Nothing was used on the third day.
    assert_eq!(heights, ["75.00%", "46.88%", "28.12%"]);
    assert_eq!(rows(&page)?[1], ["Mon, 21 December", "1.5 kWh"]);
    Ok(())
}

#[test]
fn a_door_says_from_when_until_when_it_was_open() -> TestResult {
    let page = page(
        (Domain::BinarySensor, "door"),
        Span::Day,
        Some(&door()),
        Lang::En,
    )?;
    let past = past(&page)?;
    let facts = past.all_with_class("facts")[0].words();
    assert_eq!(facts, "Open: 2 h 30 min · How often: 2");
    let bar = past.all_with_class("low")[0];
    assert_eq!(bar.all_with_class("on").len(), 3);
    assert_eq!(bar.all_with_class("off").len(), 2);
    // A moment is wide enough to be seen.
    let widths: Vec<_> = bar
        .all("rect")
        .iter()
        .filter_map(|r| r.get("width"))
        .collect();
    assert_eq!(widths[1], "0.30%");
    // The hours nobody knows about are in the key too, because there are some.
    let key: Vec<String> = past.all_with_class("key")[0]
        .texts()
        .iter()
        .map(|t| (*t).to_owned())
        .collect();
    assert_eq!(key, ["Open", "Closed", "Unknown"]);
    let expected = [
        vec!["When", "How long"],
        vec!["12:10 –", "1 h"],
        vec!["7:42 – 7:42", "under a minute"],
        vec!["– 15:30", "1 h 30 min"],
    ];
    assert_eq!(rows(&page)?, expected);
    Ok(())
}

#[test]
fn what_happens_all_the_time_is_told_by_the_hour_or_the_day() -> TestResult {
    let mut often = door();
    often.is_rough = true;
    let shown = page(
        (Domain::BinarySensor, "door"),
        Span::Day,
        Some(&often),
        Lang::En,
    )?;
    let expected = [
        vec!["When", "How long", "How often"],
        vec!["13:00", "10 min", "0"],
        vec!["12:00", "50 min", "1"],
        vec!["6:00", "under a minute", "1"],
        vec!["15:00", "30 min", "0"],
        vec!["14:00", "1 h", "0"],
    ];
    assert_eq!(rows(&shown)?, expected);

    let shown = page(
        (Domain::Light, ""),
        Span::Week,
        Some(&lamp(Span::Week)),
        Lang::De,
    )?;
    let facts = past(&shown)?.all_with_class("facts")[0].words();
    assert_eq!(facts, "An: 16 Std. 40 Min. · Wie oft: 20");
    assert_eq!(past(&shown)?.all("rect").len(), 5);
    let rows = rows(&shown)?;
    assert_eq!(rows[1], ["Do, 24. Dezember", "3 Std. 20 Min.", "4"]);
    // On one day it was off, and about another one nobody knows.
    assert_eq!(rows.len(), 6);
    Ok(())
}

/// Whoever cannot see the drawing hears nothing of it: everything is in the
/// sentence and in the table. Whoever cannot tell two colours apart sees another
/// shape.
#[test]
fn nothing_depends_on_the_drawing_or_on_its_colours() -> TestResult {
    for lang in Lang::ALL {
        for page in pages_with_a_past(lang)? {
            let past = past(&page)?;
            for svg in past.all("svg") {
                let is_inside = past
                    .all_with_class("chart")
                    .iter()
                    .chain(&past.all_with_class("key"))
                    .any(|one| {
                        one.get("aria-hidden") == Some("true") && one.all("svg").contains(&svg)
                    });
                assert!(is_inside, "{svg:?}");
            }
            for on in past.all_with_class("on") {
                assert_eq!(on.name, "rect");
            }
            for off in past.all_with_class("off") {
                assert_eq!(off.name, "line");
            }
        }
    }
    Ok(())
}

/// No drawing leaves its frame, whatever a sensor says.
#[test]
fn strange_numbers_have_a_drawing_too() -> TestResult {
    for values in [
        [0.0, 0.0],
        [-3.0, -3.0],
        [1e-9, 2e-9],
        [-1e15, 1e15],
        [1e300, 1e300],
        [21.0, 21.000_000_1],
    ] {
        let mut recent = recent(Span::Day);
        let first = recent.parts[0].from;
        for (at, value) in [first, first + HOUR].into_iter().zip(values) {
            recent.line.push(Point {
                at,
                value: Some(exactly(value)),
            });
        }
        let page = page((Domain::Sensor, ""), Span::Day, Some(&recent), Lang::En)?;
        let past = past(&page)?;
        let line = past.all_with_class("line")[0].get("d").ok_or("no path")?;
        for number in line.split(['M', 'L', ' ']).filter(|part| !part.is_empty()) {
            let number: f64 = number.parse()?;
            assert!((0.0..=1000.0).contains(&number), "{values:?}: {line}");
        }
        let across = past.all_with_class("grid").len();
        assert!((2..=6).contains(&across), "{values:?}: {across}");
    }
    Ok(())
}

#[test]
fn a_page_asks_only_about_what_a_device_measures_or_does() {
    let state = EntityState::on_off;
    let unit = state("21").with_string("unit", "°C");
    let class = |class| state("on").with_string("device_class", class);
    let temperature = Some(Wanted::Attribute("current_temperature"));
    for (domain, state, expected) in [
        (Domain::Light, state("on"), Some(Wanted::OnAndOff)),
        (Domain::Fan, state("on"), Some(Wanted::OnAndOff)),
        (Domain::Lock, state("locked"), Some(Wanted::OnAndOff)),
        (Domain::Cover, state("open"), Some(Wanted::OnAndOff)),
        (Domain::BinarySensor, class("door"), Some(Wanted::OnAndOff)),
        // Who is at home is nobody's past.
        (Domain::BinarySensor, class("presence"), None),
        (Domain::Climate, state("heat"), temperature),
        (Domain::Sensor, unit, Some(Wanted::Number)),
        (Domain::Sensor, state("some words"), None),
        (Domain::Scene, state(""), None),
        (Domain::Camera, state("idle"), None),
    ] {
        assert_eq!(wanted(domain, &state), expected, "{domain:?} {state:?}");
    }
    for (domain, state, expected) in [
        (Domain::Light, "on", Some(true)),
        (Domain::Light, "off", Some(false)),
        (Domain::Light, "unavailable", None),
        (Domain::Light, "unknown", None),
        (Domain::Cover, "closed", Some(false)),
        (Domain::Cover, "closing", Some(true)),
        (Domain::Lock, "locked", Some(false)),
        (Domain::Lock, "jammed", Some(true)),
        (Domain::MediaPlayer, "standby", Some(false)),
        (Domain::MediaPlayer, "paused", Some(true)),
    ] {
        assert_eq!(is_on(domain, state), expected, "{domain:?} {state}");
    }
}
