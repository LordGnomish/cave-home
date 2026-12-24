// SPDX-License-Identifier: Apache-2.0
//! The averages and the growth of random histories, as Home Assistant makes
//! them: `tests/data/ask_home_assistant.py` has asked its own code.

use super::questions::change;
use super::support::TestResult;
use crate::store::segment::FIVE_MINUTES;
use crate::store::value::{Entry, Number};
use crate::store::window::{Meter, Rule, resets, windows_of};
use serde_json::Value as Json;

const ASKED: &str = include_str!("../../../tests/data/home_assistant.json");

fn list(json: &Json) -> &[Json] {
    json.as_array().map_or(&[], Vec::as_slice)
}

/// The states of a history, and when it said that the meter began again.
fn states(history: &Json, place: usize) -> Vec<Entry> {
    let said = list(history).iter().filter_map(|said| {
        let state = said[place].as_str()?;
        Some(change("sensor.one", said[0].as_i64()? * 1_000, state))
    });
    said.map(|change| Entry {
        at: change.at,
        value: change.value,
    })
    .collect()
}

#[test]
fn what_numbers_did_is_what_home_assistant_makes_of_them() -> TestResult {
    let asked: Json = serde_json::from_str(ASKED)?;
    let histories = list(&asked["histories"]);
    assert_eq!(histories.len(), 240);
    let mut compared = 0;
    for (number, history) in histories.iter().enumerate() {
        let meter = match history[0].as_str() {
            Some("measurement") => Meter::None,
            Some("measurement_angle") => Meter::Angle,
            Some("total") => Meter::Total,
            Some("total_increasing") => Meter::Increasing,
            other => return Err(format!("no such class: {other:?}").into()),
        };
        let mut rule = Rule::from(meter);
        if meter == Meter::Total {
            rule.resets = resets(None, &states(&history[1], 2));
        }
        // The first five minutes begin with the last state before them.
        let all = states(&history[1], 1);
        let earlier = all.iter().take_while(|state| state.at <= 0).count();
        let all = &all[earlier.saturating_sub(1)..];
        let first = all.first().ok_or("no state")?.at;
        let expected = list(&history[2]);
        let end = i64::try_from(expected.len())? * FIVE_MINUTES;
        let windows = windows_of(None, all, (first, end), FIVE_MINUTES, &rule);
        let mut sum = 0.0;
        let mut said = 0.0;
        for (place, expected) in (0..).zip(expected) {
            let start = place * FIVE_MINUTES;
            let window = windows.iter().find(|window| window.start == start);
            let case = format!("{number}, {:?}, {place}: {window:?} {expected}", history[0]);
            let is = |found: f64, name: usize, by: f64| {
                let expected = expected[name].as_f64();
                assert!(expected.is_some_and(|e| (e - found).abs() <= by), "{case}");
            };
            match (meter, window) {
                (Meter::None, Some(window)) => {
                    is(window.mean.value(), 0, 0.000_6);
                    is(window.smallest.value(), 1, 1e-9);
                    is(window.largest.value(), 2, 1e-9);
                }
                (Meter::Angle, Some(window)) => {
                    let mean = expected[0].as_f64().ok_or("no mean")?;
                    let off = (window.mean.value() - mean + 540.0).rem_euclid(360.0) - 180.0;
                    assert!(off.abs() < 0.001, "{case}");
                    is(window.growth.value() * 300.0, 3, 0.001);
                }
                (Meter::Total | Meter::Increasing, window) => {
                    sum += window.map_or(0.0, |window| window.growth.value());
                    said = expected[4].as_f64().unwrap_or(said);
                    assert!((sum - said).abs() < 1e-6, "{sum} {case}");
                }
                (_, None) => return Err(case.into()),
            }
            compared += 1;
        }
    }
    assert_eq!(compared, 1_440);
    Ok(())
}

#[test]
fn a_number_is_what_home_assistant_takes_for_one() -> TestResult {
    let asked: Json = serde_json::from_str(ASKED)?;
    for one in list(&asked["numbers"]) {
        let text = one[0].as_str().ok_or("no text")?;
        assert_eq!(
            Some(Number::measured(text).is_some()),
            one[1].as_bool(),
            "`{text}`"
        );
    }
    for (text, value) in [
        ("+5", "5"),
        ("05.50", "5.50"),
        (".5", "0.5"),
        ("-.5", "-0.5"),
        ("5.", "5"),
        (" 5\n", "5"),
        ("21.50", "21.50"),
    ] {
        let found = Number::measured(text).map(|number| number.to_string());
        assert_eq!(found.as_deref(), Some(value), "`{text}`");
    }
    for text in [".", "+", "-", "+-5", "5.x", "e5"] {
        assert_eq!(Number::measured(text), None, "`{text}`");
    }
    Ok(())
}
