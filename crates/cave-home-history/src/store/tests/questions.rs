// SPDX-License-Identifier: Apache-2.0
//! The questions a family asks.

use super::disk::TestDisk;
use super::model::{START, open};
use super::support::{Dice, TestResult};
use crate::store::history::History;
use crate::store::segment::{DAY, FIVE_MINUTES, HOUR};
use crate::store::value::{Change, Description, Number, Value};
use crate::store::zone::{Period, Zone};
use std::sync::Arc;

pub fn change(id: &str, at: i64, state: &str) -> Change {
    let value = match state {
        "" => Value::Nothing,
        _ => Number::parse(state).map_or_else(|| Value::Word(state.into()), Value::Number),
    };
    Change {
        entity_id: id.into(),
        at,
        value,
        description: None,
    }
}

/// A home in which `changes` happened, up to `now`.
fn home(changes: &[Change], now: i64) -> Result<History, Box<dyn std::error::Error>> {
    let history = open(&TestDisk::default())?;
    history.record(changes);
    history.save()?;
    history.know_until(now);
    Ok(history)
}

#[test]
fn when_was_the_front_door_opened() -> TestResult {
    let door = "binary_sensor.door";
    let hours = [
        (0, "off"),
        (5, "on"),
        (6, "off"),
        (30, "on"),
        // Its battery was empty for a while, and the hub was off.
        (31, "unavailable"),
        (32, "on"),
        (40, ""),
        (50, "on"),
        (60, "off"),
        (70, "unavailable"),
        (71, "off"),
    ];
    let changes = hours.map(|(hour, state)| change(door, START + hour * HOUR, state));
    let history = home(&changes, START + 80 * HOUR)?;
    let last = |to, before: i64| {
        let found = history.last_change(door, to, START + before * HOUR);
        found.map(|entry| ((entry.at - START) / HOUR, entry.value.to_string()))
    };
    let is = |hour, state: &str| Some((hour, state.to_owned()));
    for tidied in [false, true] {
        assert_eq!(last(Some("on"), 80), is(30, "on"), "{tidied}");
        assert_eq!(last(None, 80), is(60, "off"), "{tidied}");
        assert_eq!(last(Some("on"), 30), is(5, "on"), "{tidied}");
        // Nobody knows since when it was closed at first.
        assert_eq!(last(None, 5), None, "{tidied}");
        assert_eq!(last(Some("open"), 80), None, "{tidied}");
        history.tidy(START + 20 * DAY, true)?;
    }
    Ok(())
}

#[test]
fn how_warm_was_it_last_night() -> TestResult {
    let bath = "sensor.bath";
    let changes = [
        change(bath, START, "20.0"),
        change(bath, START + 23 * HOUR, "18.5"),
        change(bath, START + 26 * HOUR, "17.50"),
    ];
    let history = home(&changes, START + 40 * HOUR)?;
    let at = |hour| {
        let found = history.state_at(bath, START + hour * HOUR);
        found.map(|s| (s.value.to_string(), s.is_average))
    };
    assert_eq!(at(-1), None);
    assert_eq!(at(22), Some(("20.0".to_owned(), false)));
    assert_eq!(at(26), Some(("17.50".to_owned(), false)));
    // Later there are only averages.
    history.know_until(START + 5 * DAY);
    history.record(&[change(bath, START + 5 * DAY, "")]);
    history.tidy(START + 9 * DAY, true)?;
    assert_eq!(at(22), Some(("20.000".to_owned(), true)));
    assert_eq!(at(30), Some(("17.5000".to_owned(), true)));
    Ok(())
}

#[test]
fn a_day_has_23_or_25_hours_when_the_clock_changes() -> TestResult {
    let zone = Zone::named("Europe/Berlin").ok_or("no such zone")?;
    // 28 March 2027, 00:00 in Berlin is 23:00 in UTC.
    let spring = 1_806_188_400_000;
    // 31 October 2027, 00:00 in Berlin is 22:00 in UTC.
    let autumn = 1_824_933_600_000;
    for (midnight, hours) in [(spring, 23), (autumn, 25)] {
        // One litre an hour.
        let meter = Arc::new(Description {
            state_class: Some("total_increasing".into()),
            ..Description::default()
        });
        let litres = (0..=96).map(|hour| Change {
            description: Some(meter.clone()),
            ..change(
                "sensor.water",
                midnight + (hour - 24) * HOUR,
                &hour.to_string(),
            )
        });
        let changes: Vec<_> = litres.collect();
        let now = midnight + 72 * HOUR;
        let history = home(&changes, now)?;
        for tidied in [false, true] {
            let days =
                history.statistics(&["sensor.water"], midnight - DAY, now, Period::Day, &zone);
            let day = days[0]
                .1
                .iter()
                .find(|day| day.start == midnight)
                .ok_or("no day")?;
            assert_eq!(day.end - day.start, hours * HOUR, "{tidied}");
            assert_eq!(day.known_for, hours * HOUR, "{tidied}");
            assert!(
                (day.growth - f64::from(i32::try_from(hours)?)).abs() < 1e-9,
                "{tidied}"
            );
            history.tidy(now + 20 * DAY, true)?;
        }
        // The week from Monday to Sunday is an hour shorter or longer too.
        let (start, end) = zone.around(midnight, Period::Week);
        assert_eq!(
            (end - start, end),
            ((144 + hours) * HOUR, midnight + hours * HOUR)
        );
        let (start, end) = zone.around(midnight, Period::Month);
        assert_eq!((end - start) / HOUR, 31 * 24 + hours - 24);
    }
    assert_eq!(Zone::named("Nowhere/Land"), None);
    // Where midnight is at half past in UTC, so is the hour.
    let india = Zone::named("Asia/Kolkata").ok_or("no such zone")?;
    assert_eq!(india.around(spring, Period::Hour).0, spring - HOUR / 2);
    // Where the clock goes from 00:00 to 01:00, the day begins at 01:00.
    let beirut = Zone::named("Asia/Beirut").ok_or("no such zone")?;
    let (start, end) = beirut.around(spring, Period::Day);
    assert_eq!((start, end - start), (spring - HOUR, 23 * HOUR));
    Ok(())
}

#[test]
fn a_line_has_no_more_points_than_it_may() -> TestResult {
    let id = "sensor.bath";
    let mut dice = Dice::new(9);
    let mut changes = Vec::new();
    let mut at = START;
    let now = START + 12 * DAY;
    while at < now {
        at += 1 + dice.below(20 * 60_000);
        let state = if dice.once_in(20) {
            "unavailable".to_owned()
        } else {
            Number::decimal(200 + dice.below(30), 1).to_string()
        };
        changes.push(change(id, at, &state));
    }
    // One short peak.
    changes.push(change(id, START + 11 * DAY, "99.5"));
    changes.push(change(id, START + 11 * DAY + 1, "20.5"));
    let history = home(&changes, now)?;
    for _ in 0..2 {
        for span in [HOUR, DAY / 3, 2 * DAY, 12 * DAY] {
            for most in [1, 2, 3, 50, 333] {
                let line = history.line(id, now - span, now, most);
                assert!(
                    !line.is_empty() && line.len() <= most,
                    "{span} {most}: {}",
                    line.len()
                );
                assert!(line.windows(2).all(|w| w[0].at < w[1].at));
                assert!(line.iter().all(|p| (now - span..now).contains(&p.at)));
                if span == 2 * DAY {
                    let largest = line.iter().filter_map(|p| p.value).map(|v| v.largest);
                    assert!(largest.fold(0.0, f64::max) > 99.0, "the peak is gone");
                }
            }
        }
        // Few enough states are shown as they are.
        let exact = history.line(id, now - HOUR, now, 1_000);
        let states = history.states(&[id], now - HOUR, now).remove(0);
        let numbers = states.changes.iter().filter(|s| s.value.number().is_some());
        let shown = exact
            .iter()
            .filter(|p| p.value.is_some() && p.at > now - HOUR);
        assert_eq!(shown.count(), numbers.count());
        history.tidy(now, true)?;
    }
    assert!(history.line(id, now, now, 10).is_empty());
    assert!(history.line(id, now - DAY, now, 0).is_empty());
    assert!(history.line("sensor.none", now - DAY, now, 10).is_empty());
    Ok(())
}

#[test]
fn a_line_has_a_gap_where_nothing_is_known() -> TestResult {
    let id = "sensor.bath";
    let minutes = [(0, "20"), (60, ""), (180, "22"), (210, "unavailable")];
    let changes = minutes.map(|(minute, state)| change(id, START + minute * 60_000, state));
    let now = START + 4 * HOUR;
    let history = home(&changes, now)?;
    // The states themselves, and a point for each half hour.
    for most in [100, 5] {
        let line = history.line(id, START, now, most);
        let mut means: Vec<_> = line.iter().map(|p| p.value.map(|v| v.mean)).collect();
        means.dedup();
        assert_eq!(means, [Some(20.0), None, Some(22.0), None], "{most}");
    }
    Ok(())
}

#[test]
fn the_logbook_tells_what_happened_in_its_order() -> TestResult {
    let mut changes = vec![
        change("light.hall", START, "off"),
        change("binary_sensor.door", START + 1, "off"),
        change("sensor.bath", START + 2, "21"),
        change("binary_sensor.door", START + 10, "on"),
        change("light.hall", START + 20, "on"),
        change("sensor.bath", START + 25, "22"),
        change("light.hall", START + 30, "unavailable"),
        change("light.hall", START + 40, "on"),
        change("binary_sensor.door", START + 9 * DAY, "off"),
        change("light.hall", START + 9 * DAY, "off"),
    ];
    changes[3].description = Some(Arc::new(Description {
        name: Some("Front door".into()),
        ..Description::default()
    }));
    let history = home(&changes, START + 10 * DAY)?;
    let all = [
        (10, "binary_sensor.door", "on"),
        (20, "light.hall", "on"),
        (9 * DAY, "binary_sensor.door", "off"),
        (9 * DAY, "light.hall", "off"),
    ];
    let told = |ids: &[&str], from: i64, most| -> Vec<(i64, String, String)> {
        let events = history.events(ids, START + from, START + 10 * DAY, most);
        let event = |e: crate::store::query::Event| {
            (e.at - START, e.entity_id.to_string(), e.state.to_string())
        };
        events.into_iter().map(event).collect()
    };
    let expected = |list: &[(i64, &str, &str)]| -> Vec<(i64, String, String)> {
        let event =
            |(at, id, state): &(i64, &str, &str)| (*at, (*id).to_owned(), (*state).to_owned());
        list.iter().map(event).collect()
    };
    for tidied in [false, true] {
        assert_eq!(told(&[], 0, 100), expected(&all), "{tidied}");
        assert_eq!(
            told(&["light.hall"], 0, 100),
            expected(&[all[1], all[3]]),
            "{tidied}"
        );
        assert_eq!(told(&[], 0, 1), expected(&all[..1]), "{tidied}");
        // Both of the same moment.
        assert_eq!(told(&[], 11, 2), expected(&all[1..]), "{tidied}");
        assert!(told(&[], 0, 0).is_empty());
        history.tidy(START + 20 * DAY, true)?;
    }
    let events = history.events(&["binary_sensor.door"], START, START + DAY, 1);
    assert_eq!(events[0].name.as_deref(), Some("Front door"));
    Ok(())
}

#[test]
fn two_states_in_one_millisecond_are_both_there() -> TestResult {
    let id = "light.hall";
    let states = ["on", "off", "on", "on"].map(|state| change(id, START, state));
    let history = home(&states, START + 10)?;
    let found = history.states(&[id], START, START + 10).remove(0).changes;
    let found: Vec<_> = found
        .iter()
        .map(|s| (s.at - START, s.value.to_string()))
        .collect();
    let expected = [(0, "on"), (1, "off"), (2, "on")];
    assert_eq!(found, expected.map(|(at, state)| (at, state.to_owned())));
    Ok(())
}

#[test]
fn what_comes_late_counts_in_the_averages() -> TestResult {
    let id = "sensor.bath";
    let mean = |history: &History, day: i64| {
        let from = START + day * DAY;
        let days = history.statistics(&[id], from, from + DAY, Period::Day, &Zone::utc());
        days[0].1.first().map(|day| day.mean)
    };
    let changes: Vec<_> = (0..4)
        .map(|day| change(id, START + day * DAY, "20"))
        .collect();
    let now = START + 3 * DAY + HOUR;
    let history = home(&changes, now)?;
    history.tidy(now, true)?;
    assert_eq!(mean(&history, 1), Some(20.0));
    // Half a day of 10, and the day after begins with it.
    history.record(&[change(id, START + DAY + DAY / 2, "10")]);
    history.record(&[change(id, START + 2 * DAY + DAY / 2, "20")]);
    assert_eq!(mean(&history, 1), Some(15.0));
    for round in 0..2 {
        history.tidy(now + round * 5 * DAY, true)?;
        assert_eq!(mean(&history, 1), Some(15.0), "{round}");
        assert_eq!(mean(&history, 2), Some(20.0), "{round}");
    }
    // Later than that it is added to the averages of the time.
    history.record(&[change(id, START + DAY + 3 * FIVE_MINUTES, "50")]);
    history.tidy(now + 5 * DAY, true)?;
    let from = START + DAY;
    for _ in 0..2 {
        let days = history.statistics(&[id], from, from + DAY, Period::Day, &Zone::utc());
        let day = days[0].1.first().ok_or("no average")?;
        // Between 50 and what was 20 for half a day and 10 for the other.
        assert!((day.mean - 32.34).abs() < 0.1, "{}", day.mean);
        assert_eq!(day.known_for, DAY);
        history.know_until(now + 40 * DAY);
        history.tidy(now + 40 * DAY, true)?;
    }
    Ok(())
}

#[test]
fn a_number_that_stays_the_same_for_weeks_is_known_all_the_time() -> TestResult {
    let id = "sensor.tank";
    let history = home(&[change(id, START + HOUR, "70")], START)?;
    for day in 1..80 {
        let now = START + day * DAY + HOUR;
        history.know_until(now);
        history.tidy(now, true)?;
        let days = history.statistics(&[id], START, now, Period::Day, &Zone::utc());
        assert_eq!(days[0].1.len(), usize::try_from(day + 1)?);
        assert!(days[0].1.iter().all(|day| (day.mean - 70.0).abs() < 1e-9));
        let line = history.line(id, START, now, 50);
        assert!(line.iter().all(|point| point.value.is_some()), "{day}");
        // Something else happens now and then.
        if day % 9 == 0 {
            history.record(&[change("light.hall", now, "on")]);
        }
    }
    Ok(())
}
