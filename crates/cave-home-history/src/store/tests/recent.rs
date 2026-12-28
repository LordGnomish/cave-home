// SPDX-License-Identifier: Apache-2.0
//! The last hours, days and months of one thing.

use super::disk::TestDisk;
use super::model::{SMALL, settings};
use super::questions::change;
use super::support::TestResult;
use crate::store::history::History;
use crate::store::segment::{DAY, HOUR};
use crate::store::value::{Change, Description};
use crate::store::{On, Piece, Settings, Span, Zone};
use std::sync::Arc;

const MINUTE: i64 = 60_000;
/// Midnight at the beginning of 26 October 2026 in Berlin. The clocks were
/// turned back the night before.
const MONDAY: i64 = 1_792_969_200_000;
/// Ten past one in the afternoon.
const NOW: i64 = MONDAY + 13 * HOUR + 10 * MINUTE;
const DOOR: &str = "binary_sensor.door";

fn home(changes: &[Change]) -> Result<History, Box<dyn std::error::Error>> {
    let settings = Settings {
        zone: Zone::named("Europe/Berlin").ok_or("no such zone")?,
        ..settings()
    };
    let history = History::on(Arc::new(TestDisk::default()), &settings, SMALL)?;
    history.record(changes);
    history.know_until(NOW);
    Ok(history)
}

fn is_on(state: &str) -> Option<bool> {
    match state {
        "on" | "opening" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

const fn piece(from: i64, to: i64, is_on: bool) -> Piece {
    Piece { from, to, is_on }
}

#[test]
fn a_day_is_the_hour_of_now_and_the_23_before() -> TestResult {
    let opened = NOW - 2 * HOUR - 20 * MINUTE;
    let history = home(&[
        change(DOOR, MONDAY - 9 * DAY, "off"),
        change(DOOR, opened, "opening"),
        change(DOOR, opened + 10_000, "on"),
        change(DOOR, opened + 30 * MINUTE, "off"),
        change(DOOR, opened + 40 * MINUTE, "unavailable"),
        change(DOOR, opened + 60 * MINUTE, "on"),
        change(DOOR, opened + 61 * MINUTE, "off"),
    ])?;
    let day = history.recent(DOOR, None, Span::Day, NOW, &is_on);
    let day = day.ok_or("nothing")?;
    let first = MONDAY + 13 * HOUR - 23 * HOUR;
    assert_eq!((day.from, day.to), (first, NOW));
    assert_eq!(day.parts.len(), 24);
    assert_eq!((day.line.len(), day.is_rough), (0, false));
    assert_eq!(
        day.pieces,
        [
            piece(first, opened, false),
            piece(opened, opened + 30 * MINUTE, true),
            piece(opened + 30 * MINUTE, opened + 40 * MINUTE, false),
            piece(opened + 60 * MINUTE, opened + 61 * MINUTE, true),
            piece(opened + 61 * MINUTE, NOW, false),
        ]
    );
    // It was opened at 10:50, ten minutes before the hour was over.
    let on: Vec<_> = day.parts.iter().map(|part| part.on).collect();
    let expected = |times, minutes: i64, known: i64| {
        Some(On {
            times,
            lasted: minutes * MINUTE,
            known: known * MINUTE,
        })
    };
    assert_eq!(on[19], expected(0, 0, 60));
    assert_eq!(on[20], expected(1, 10, 60));
    assert_eq!(on[21], expected(1, 21, 40));
    assert_eq!(on[23], expected(0, 0, 10));
    Ok(())
}

#[test]
fn a_week_is_made_of_the_days_of_the_home() -> TestResult {
    let sunday = MONDAY - 25 * HOUR;
    let history = home(&[
        change(DOOR, sunday - HOUR, "off"),
        change(DOOR, sunday + HOUR, "on"),
        change(DOOR, MONDAY + HOUR, "off"),
    ])?;
    let week = history.recent(DOOR, None, Span::Week, NOW, &is_on);
    let week = week.ok_or("nothing")?;
    assert_eq!(week.parts.len(), 7);
    let lasts: Vec<i64> = week.parts.iter().map(|p| (p.to - p.from) / HOUR).collect();
    assert_eq!(lasts, [24, 24, 24, 24, 24, 25, 24]);
    let of = |part: usize| week.parts[part].on.map(|on| (on.times, on.lasted / HOUR));
    // Nobody knows what was before.
    assert_eq!([of(0), of(3)], [None; 2]);
    // It was open all night, and opened once.
    assert_eq!(
        [of(4), of(5), of(6)],
        [Some((0, 0)), Some((1, 24)), Some((0, 1))]
    );
    assert_eq!(week.pieces, []);
    for (span, count) in [(Span::Hours, 6), (Span::Month, 30), (Span::Year, 12)] {
        let recent = history.recent(DOOR, None, span, NOW, &is_on);
        assert_eq!(recent.ok_or("nothing")?.parts.len(), count, "{span:?}");
    }
    Ok(())
}

#[test]
fn something_that_happens_all_the_time_has_no_more_pieces_than_there_is_room() -> TestResult {
    let first = MONDAY + 13 * HOUR - 23 * HOUR;
    let mut changes = Vec::new();
    for minute in 0..600 {
        changes.push(change(DOOR, first + 2 * minute * MINUTE, "on"));
        changes.push(change(DOOR, first + 2 * minute * MINUTE + 1_000, "off"));
    }
    let history = home(&changes)?;
    let day = history.recent(DOOR, None, Span::Day, NOW, &is_on);
    let day = day.ok_or("nothing")?;
    assert!(day.is_rough);
    assert!(day.pieces.len() <= 288, "{}", day.pieces.len());
    assert_eq!(
        day.pieces.first().map(|one| (one.from, one.is_on)),
        Some((first, true))
    );
    assert_eq!(
        day.pieces.last().map(|one| (one.to, one.is_on)),
        Some((NOW, false))
    );
    for two in day.pieces.windows(2) {
        assert_eq!(two[0].to, two[1].from);
        assert_ne!(two[0].is_on, two[1].is_on);
    }
    // The numbers are exact all the same.
    let hour = On {
        times: 30,
        lasted: 30_000,
        known: HOUR,
    };
    assert_eq!(day.parts[0].on, Some(hour));
    Ok(())
}

#[test]
fn a_number_has_a_line_and_what_it_did_in_each_part() -> TestResult {
    let id = "climate.bath";
    let warm = "climate.bath#current_temperature";
    let description = |class: &str| {
        Some(Arc::new(Description {
            name: Some("Bath".into()),
            unit: Some("kWh".into()),
            device_class: None,
            state_class: (!class.is_empty()).then(|| class.into()),
        }))
    };
    let meter = |at, value| Change {
        description: description("total_increasing"),
        ..change("sensor.meter", at, value)
    };
    let history = home(&[
        change(id, MONDAY, "heat"),
        change(warm, MONDAY + HOUR, "19"),
        change(warm, MONDAY + 2 * HOUR, "21"),
        meter(MONDAY - 5 * HOUR, "100"),
        meter(MONDAY + HOUR, "102.5"),
        meter(MONDAY + 3 * HOUR, "103"),
    ])?;
    let attribute = Some("current_temperature");
    let week = history.recent(id, attribute, Span::Week, NOW, &is_on);
    let week = week.ok_or("nothing")?;
    assert_eq!((week.line.len(), week.pieces.len()), (2, 0));
    let today = week.parts[6];
    let number = today.number.ok_or("no number")?;
    assert_eq!([number.smallest, number.largest], [19.0, 21.0]);
    assert_eq!((today.growth, today.on), (None, None));
    assert_eq!(week.parts[5].number, None);

    let week = history.recent("sensor.meter", None, Span::Week, NOW, &is_on);
    let week = week.ok_or("nothing")?;
    assert_eq!(week.unit.as_deref(), Some("kWh"));
    assert_eq!(week.parts[6].growth, Some(3.0));
    assert_eq!(week.parts[0].growth, None);
    for (id, attribute) in [("sensor.none", None), (id, Some("none")), (warm, None)] {
        assert_eq!(history.recent(id, attribute, Span::Week, NOW, &is_on), None);
    }
    Ok(())
}
