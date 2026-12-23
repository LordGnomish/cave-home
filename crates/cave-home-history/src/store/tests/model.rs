// SPDX-License-Identifier: Apache-2.0
//! The store compared with a list of everything that ever happened.

use super::disk::TestDisk;
use super::support::{Dice, TestResult};
use crate::store::history::{History, Sizes};
use crate::store::segment::DAY;
use crate::store::value::{Change, Description, Entry, Number, Value};
use crate::store::window::{Meter, Rule, Standing, Sum, windows_of};
use crate::store::zone::{Period, Zone};
use crate::store::{Keep, Settings};
use std::collections::BTreeMap;
use std::sync::Arc;

/// A Monday.
pub const START: i64 = 20_440 * DAY;

/// Small files, so that a test with few states has many of them.
pub const SMALL: Sizes = Sizes {
    log: 2_048,
    hot: 60,
    most: 100_000,
};

pub fn settings() -> Settings {
    Settings {
        keep: Keep {
            detail_days: 3,
            five_minutes_days: 9,
            hours_days: 3_660,
        },
        keep_free: 0,
        ..Settings::default()
    }
}

pub fn open(disk: &TestDisk) -> Result<History, Box<dyn std::error::Error>> {
    Ok(History::on(Arc::new(disk.clone()), &settings(), SMALL)?)
}

/// Everything that ever happened.
#[derive(Debug, Clone, Default)]
pub struct Model(pub BTreeMap<Arc<str>, BTreeMap<i64, Value>>);

impl Model {
    pub fn add(&mut self, change: &Change) {
        let states = self.0.entry(change.entity_id.clone()).or_default();
        states.insert(change.at, change.value.clone());
    }

    pub fn states(&self, id: &str, from: i64, to: i64) -> Vec<Entry> {
        let states = self.0.get(id).into_iter().flat_map(|s| s.range(from..to));
        let entry = |(at, value): (&i64, &Value)| Entry {
            at: *at,
            value: value.clone(),
        };
        states.map(entry).collect()
    }

    /// The state at the time `at`, if there was one.
    fn known(&self, id: &str, at: i64) -> Option<Standing> {
        self.standing(id, at).filter(|s| s.value != Value::Nothing)
    }

    /// The state at the time `at`, and the last number up to there.
    pub fn standing(&self, id: &str, at: i64) -> Option<Standing> {
        let states = self.states(id, 0, at + 1);
        let last = states.last()?;
        Some(Standing {
            since: last.at,
            value: last.value.clone(),
            number: states.iter().rev().find_map(|s| s.value.number()),
        })
    }

    /// What a number did on a day, or in an hour, or in the part of it up to
    /// `to`.
    pub fn sum(&self, id: &str, from: i64, to: i64, meter: Meter) -> Sum {
        let before = self.standing(id, from - 1);
        let states = self.states(id, from, to);
        let mut sum = Sum::new(meter);
        for window in windows_of(
            before.as_ref(),
            &states,
            (from, to),
            DAY,
            &Rule::from(meter),
        ) {
            sum.add(&window);
        }
        sum
    }
}

pub const IDS: [&str; 4] = [
    "binary_sensor.door",
    "light.hall",
    "sensor.energy",
    "sensor.bath",
];

/// What the entities say from `from` to `to`.
pub fn happenings(dice: &mut Dice, from: i64, to: i64) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut at = from;
    let mut energy = (from - START) / 60_000;
    loop {
        at += 1 + dice.below(5 * 3_600_000);
        if at >= to {
            return changes;
        }
        let id = IDS[dice.index(IDS.len())];
        let is_number = id.starts_with("sensor");
        let value = if dice.once_in(9) {
            Value::Word("unavailable".into())
        } else if dice.once_in(30) {
            Value::Nothing
        } else if id == "sensor.energy" {
            energy += dice.below(50);
            Value::Number(Number::decimal(energy, 2))
        } else if is_number {
            Value::Number(Number::decimal(dice.below(400) - 100, 1))
        } else {
            Value::Word(if dice.once_in(2) { "on" } else { "off" }.into())
        };
        let description = Description {
            name: Some(if at - START > 8 * DAY { "New" } else { "Old" }.into()),
            unit: is_number.then(|| "kWh".into()),
            device_class: None,
            state_class: (id == "sensor.energy").then(|| "total_increasing".into()),
        };
        changes.push(Change {
            entity_id: id.into(),
            at,
            value,
            description: Some(Arc::new(description)),
        });
    }
}

pub fn meter(id: &str) -> Meter {
    match id {
        "sensor.energy" => Meter::Increasing,
        _ => Meter::None,
    }
}

fn close(a: f64, b: f64, by: f64) -> bool {
    (a - b).abs() <= by
}

/// Compare `history` with what has happened up to `now`.
pub fn compare(history: &History, model: &Model, now: i64) -> TestResult {
    history.know_until(now);
    let today = now.div_euclid(DAY);
    let detail = (today - 2) * DAY;
    for id in IDS {
        // The details of the last days.
        let found = history.states(&[id], detail, now);
        let expected = model.states(id, detail, now);
        assert_eq!(found[0].changes, expected, "{id} at {now}");
        let before = model.known(id, detail - 1);
        let since = |s: &Standing| Entry {
            at: s.since,
            value: s.value.clone(),
        };
        let old_number = before.as_ref().is_some_and(|s| s.value.number().is_some());
        if !old_number {
            assert_eq!(
                found[0].before,
                before.as_ref().map(since),
                "{id} before {detail}"
            );
        }
        // The words of all days, and since when.
        let words = |entries: Vec<Entry>| -> Vec<Entry> {
            entries
                .into_iter()
                .filter(|e| e.value.number().is_none())
                .collect()
        };
        let found = history.states(&[id], START, now).remove(0).changes;
        assert_eq!(words(found), words(model.states(id, START, now)), "{id}");
        for at in (START..now).step_by(29 * 3_600_000 + 1) {
            let found = history.state_at(id, at);
            let expected = model.known(id, at);
            let is_word = expected.as_ref().is_none_or(|s| s.value.number().is_none());
            if is_word || at >= detail {
                let found = found.map(|f| (f.since, f.value, f.is_average));
                assert_eq!(
                    found,
                    expected.map(|s| (s.since, s.value, false)),
                    "{id} at {at}"
                );
            } else {
                let hour = at - at.rem_euclid(3_600_000);
                let sum = model.sum(id, hour, (hour + 3_600_000).min(now), meter(id));
                let found = found
                    .and_then(|f| f.value.number())
                    .ok_or_else(|| {
                        format!(
                            "no number of {id} at {at}: {:?} {expected:?}",
                            history.state_at(id, at)
                        )
                    })?
                    .value();
                assert!(
                    found >= sum.smallest - 0.01 && found <= sum.largest + 0.01,
                    "{id} at {at}: {found}"
                );
            }
        }
    }
    compare_days(history, model, now)
}

/// Compare the averages of the days up to `now`.
fn compare_days(history: &History, model: &Model, now: i64) -> TestResult {
    let today = now.div_euclid(DAY);
    let utc = Zone::utc();
    for id in ["sensor.energy", "sensor.bath"] {
        let days = history.statistics(&[id], START, now, Period::Day, &utc);
        let mut days = days[0].1.iter().peekable();
        for day in START / DAY..=today {
            let (from, to) = (day * DAY, ((day + 1) * DAY).min(now));
            let expected = model.sum(id, from, to, meter(id));
            let Some(mean) = expected.mean() else {
                assert!(days.peek().is_none_or(|d| d.start != from), "{id} on {day}");
                continue;
            };
            let found = days
                .next()
                .ok_or_else(|| format!("{id}: day {day} of {today} is missing"))?;
            assert_eq!(
                (found.start, found.known_for),
                (from, expected.covered),
                "{id} on {day}"
            );
            assert!(
                close(found.mean, mean, 0.002),
                "{id} on {day}: {} {mean}",
                found.mean
            );
            assert!(
                close(found.smallest, expected.smallest, 1e-9),
                "{id} on {day}"
            );
            assert!(
                close(found.largest, expected.largest, 1e-9),
                "{id} on {day}"
            );
            assert!(
                close(found.growth, expected.growth(), 0.006),
                "{id} on {day}: {} {}",
                found.growth,
                expected.growth()
            );
            assert_eq!(found.changes, expected.changes, "{id} on {day}");
        }
        assert!(days.next().is_none());
    }
    Ok(())
}

#[test]
fn it_knows_what_a_simple_list_knows() -> TestResult {
    for seed in 0..12 {
        let mut dice = Dice::new(seed);
        let disk = TestDisk::default();
        let mut history = open(&disk)?;
        let mut model = Model::default();
        let mut now = START;
        while now < START + 45 * DAY {
            let next = now + 1 + dice.below(2 * DAY);
            let mut changes = happenings(&mut dice, now, next);
            // Not everything comes in its order.
            if dice.once_in(3) {
                changes.reverse();
            }
            for some in changes.chunks(7) {
                for change in some {
                    model.add(change);
                }
                assert_eq!(history.record(some), 0);
                history.save()?;
            }
            now = next;
            if !dice.once_in(4) {
                history.tidy(now, true)?;
            }
            if dice.once_in(5) {
                drop(history);
                history = open(&disk)?;
            }
            if dice.once_in(6) {
                compare(&history, &model, now)?;
            }
        }
        history.tidy(now + DAY, true)?;
        compare(&history, &model, now + DAY)?;
        // Old days are in few files.
        assert!(disk.names().len() < 25, "{:?}", disk.names());
    }
    Ok(())
}

#[test]
fn descriptions_and_names_are_kept_with_their_time() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    let mut dice = Dice::new(5);
    for day in 0..40 {
        let from = START + day * DAY;
        history.record(&happenings(&mut dice, from, from + DAY));
        history.save()?;
        history.tidy(from + DAY, true)?;
    }
    drop(history);
    let history = open(&disk)?;
    let name = |at| {
        history
            .described("sensor.bath", at)
            .and_then(|d| d.name.clone())
    };
    assert_eq!(name(START + 6 * DAY).as_deref(), Some("Old"));
    assert_eq!(name(START + 12 * DAY).as_deref(), Some("New"));
    let entities = history.entities();
    let ids: Vec<_> = entities.iter().map(|e| &*e.entity_id).collect();
    assert_eq!(
        ids,
        IDS.iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    );
    assert!(
        entities
            .iter()
            .all(|e| e.description.name.as_deref() == Some("New"))
    );
    Ok(())
}
