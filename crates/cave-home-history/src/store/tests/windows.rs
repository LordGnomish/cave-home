// SPDX-License-Identifier: Apache-2.0
//! Averages over stretches of time.

use crate::store::value::{Entry, Number, Value};
use crate::store::window::{Meter, Rule, Standing, Sum, Window, windows_of};

fn at(at: i64, text: &str) -> Entry {
    let value = match text {
        "" => Value::Nothing,
        _ => Number::parse(text).map_or_else(|| Value::Word(text.into()), Value::Number),
    };
    Entry { at, value }
}

/// The windows of 100 milliseconds from 0 to `to`: start, for how long,
/// average, smallest, largest, growth.
fn windows(
    before: Option<&str>,
    states: &[Entry],
    to: i64,
    meter: Meter,
) -> Vec<(i64, i64, String, f64, f64, f64)> {
    let before = before.map(|text| {
        let Entry { value, .. } = at(0, text);
        Standing {
            since: -1,
            number: value.number(),
            value,
        }
    });
    let windows = windows_of(before.as_ref(), states, (0, to), 100, &Rule::from(meter));
    let row = |w: &Window| {
        let numbers = (w.smallest.value(), w.largest.value(), w.growth.value());
        (
            w.start,
            w.covered,
            w.mean.to_string(),
            numbers.0,
            numbers.1,
            numbers.2,
        )
    };
    windows.iter().map(row).collect()
}

#[test]
fn a_value_counts_for_as_long_as_it_was_the_value() {
    let states = [at(20, "10"), at(170, "40")];
    assert_eq!(
        windows(Some("20"), &states, 200, Meter::None),
        [
            // 20 for 20, 10 for 80; and 10 for 70, 40 for 30.
            (0, 100, "12.00".to_owned(), 10.0, 20.0, 0.0),
            (100, 100, "19.00".to_owned(), 10.0, 40.0, 0.0),
        ]
    );
}

#[test]
fn time_without_a_number_counts_for_nothing() {
    let states = [
        at(50, "8"),
        at(60, "unavailable"),
        at(350, "6"),
        at(400, "2"),
        at(410, ""),
    ];
    assert_eq!(
        windows(None, &states, 1_000, Meter::None),
        [
            (0, 10, "8.00".to_owned(), 8.0, 8.0, 0.0),
            (300, 50, "6.00".to_owned(), 6.0, 6.0, 0.0),
            (400, 10, "2.00".to_owned(), 2.0, 2.0, 0.0),
        ]
    );
}

#[test]
fn a_meter_grows_and_may_begin_again() {
    let growth = |meter, states: &[Entry]| -> Vec<f64> {
        let windows = windows(Some("100"), states, 400, meter);
        windows.into_iter().map(|w| w.5).collect()
    };
    // Off for a while, a little back, and begun again at 0.
    let states = [
        at(10, "103.5"),
        at(110, "unavailable"),
        at(120, "105"),
        at(210, "104.9"),
        at(310, "2"),
    ];
    let close =
        |a: &[f64], b: [f64; 4]| a.len() == 4 && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
    let increasing = growth(Meter::Increasing, &states);
    assert!(close(&increasing, [3.5, 1.5, -0.1, 2.0]), "{increasing:?}");
    // One that may also run backwards never begins again.
    let total = growth(Meter::Total, &states);
    assert!(close(&total, [3.5, 1.5, -0.1, -102.9]), "{total:?}");
    assert!(close(&growth(Meter::None, &states), [0.0; 4]));
}

/// From 102.5 to 103 is half a kilowatt hour, although 103 has no decimals.
#[test]
fn a_meter_grows_by_as_many_decimals_as_it_ever_said() {
    let states = [
        at(100, "102.5"),
        at(200, "103"),
        at(300, "103.25"),
        at(400, "104"),
    ];
    for meter in [Meter::Total, Meter::Increasing] {
        let windows = windows(Some("100"), &states, 500, meter);
        let growth: Vec<f64> = windows.iter().map(|w| w.5).collect();
        assert_eq!(growth, [0.0, 2.5, 0.5, 0.25, 0.75]);
    }
}

#[test]
fn windows_add_up() {
    let states = [at(20, "10"), at(170, "40"), at(250, "unavailable")];
    let whole = windows_of(None, &states, (0, 400), 100, &Rule::from(Meter::None));
    let mut sum = Sum::new(Meter::None);
    for window in &whole {
        sum.add(window);
    }
    // 10 for 150 and 40 for 80.
    let mean = sum.mean().unwrap_or(f64::NAN);
    assert!((mean - (1_500.0 + 3_200.0) / 230.0).abs() < 0.01, "{mean}");
    assert_eq!((sum.covered, sum.changes), (230, 2));
    assert_eq!(Sum::new(Meter::None).mean(), None);
}

#[test]
fn a_number_with_many_digits_is_not_cut_short() {
    let exact = 21.299_999_999_999_997;
    let states = [at(0, "21.299999999999997")];
    let windows = windows_of(None, &states, (0, 100), 100, &Rule::from(Meter::None));
    let numbers = windows
        .iter()
        .map(|w| (w.smallest.value(), w.largest.value()));
    assert_eq!(numbers.collect::<Vec<_>>(), [(exact, exact)]);
}
