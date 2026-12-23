// SPDX-License-Identifier: Apache-2.0
//! Much of it: a day of a large home, and two years.

use super::disk::TestDisk;
use super::model::START;
use super::support::{Dice, TestResult};
use crate::store::Settings;
use crate::store::history::{History, Sizes};
use crate::store::segment::{DAY, HOUR};
use crate::store::value::{Change, Number, Value};
use crate::store::zone::{Period, Zone};
use std::sync::Arc;

fn tenths(id: &Arc<str>, at: i64, tenths: i64) -> Change {
    Change {
        entity_id: id.clone(),
        at,
        value: Value::Number(Number::decimal(tenths, 1)),
        description: None,
    }
}

fn ids(count: usize) -> Vec<Arc<str>> {
    let id = |n| Arc::from(format!("sensor.number_{n:03}"));
    (0..count).map(id).collect()
}

/// A quarter of a day of 200 sensors, each of which says another number once a
/// minute, and a recorder that saves every second. What is written is what
/// the documentation of the store says.
#[test]
fn a_day_of_200_sensors_is_little_to_write() -> TestResult {
    let disk = TestDisk::default();
    let history = History::on(
        Arc::new(disk.clone()),
        &Settings::default(),
        Sizes::default(),
    )?;
    let ids = ids(200);
    let mut dice = Dice::new(1);
    let mut numbers: Vec<i64> = (0..200).map(|n| 200 + n).collect();
    let mut states = 0_u64;
    // The day before is there, so that the day is one like all others.
    history.record(
        &ids.iter()
            .map(|id| tenths(id, START - 1, 1))
            .collect::<Vec<_>>(),
    );
    history.save()?;
    history.tidy(START + HOUR, true)?;
    let before = disk.counts();
    for second in 0..86_400 / 4 {
        let mut changes = Vec::new();
        for (place, id) in ids.iter().enumerate() {
            if dice.once_in(60) {
                numbers[place] += dice.below(5) - 2;
                changes.push(tenths(
                    id,
                    START + second * 1_000 + dice.below(1_000),
                    numbers[place],
                ));
            }
        }
        states += changes.len() as u64;
        history.record(&changes);
        history.save()?;
        if second % 60 == 0 {
            history.tidy(START + second * 1_000, true)?;
        }
    }
    history.tidy(START + DAY + HOUR, true)?;
    let after = disk.counts();
    let bytes = after.bytes - before.bytes;
    let pages = after.pages - before.pages;
    let syncs = after.syncs - before.syncs;
    println!("{states} states: {bytes} bytes, {pages} pages of 4096, {syncs} syncs");
    assert!(states > 70_000);
    // So many bytes, and what the disk makes of them: a page each second.
    assert!(bytes < 4_500_000, "{bytes} bytes");
    assert!(pages < 24_000, "{pages} pages");
    // And the day itself, with its averages, stays small.
    let detail: u64 = files(&disk, "detail").iter().sum();
    let averages: u64 = files(&disk, "fiveminutes").iter().sum();
    let hours: u64 = files(&disk, "hours").iter().sum();
    println!("it is {detail} bytes, its averages {averages} and {hours}");
    assert!(detail < 345_000 && averages < 210_000 && hours < 60_000);
    Ok(())
}

fn files(disk: &TestDisk, kind: &str) -> Vec<u64> {
    let names = disk
        .names()
        .into_iter()
        .filter(|name| name.starts_with(kind));
    let contents = names.filter_map(|name| disk.content(&name));
    contents.map(|content| content.len() as u64).collect()
}

#[test]
fn two_years_of_a_home_can_be_asked_for() -> TestResult {
    const DAYS: i64 = 730;
    let disk = TestDisk::default();
    let settings = Settings::default();
    // The disk of the tests remembers every byte that was ever on it.
    let sizes = Sizes {
        log: 1 << 14,
        ..Sizes::default()
    };
    let history = History::on(Arc::new(disk.clone()), &settings, sizes)?;
    let ids = ids(5);
    let door: Arc<str> = "binary_sensor.door".into();
    for day in 0..DAYS {
        let from = START + day * DAY;
        let mut changes = Vec::new();
        for half_hour in 0..48 {
            let at = from + half_hour * HOUR / 2;
            for (place, id) in (0..).zip(&ids) {
                // Between 10.0 and 14.7 each day, and a tenth warmer every
                // day.
                changes.push(tenths(id, at + place, 100 + half_hour + day));
            }
        }
        for (hour, state) in [(8, "on"), (9, "off")] {
            changes.push(Change {
                entity_id: door.clone(),
                at: from + hour * HOUR,
                value: Value::Word(state.into()),
                description: None,
            });
        }
        history.record(&changes);
        history.save()?;
        history.tidy(from + DAY + HOUR, true)?;
    }
    drop(history);
    let history = History::on(Arc::new(disk.clone()), &settings, sizes)?;
    let end = START + DAYS * DAY;
    history.know_until(end);
    let all: Vec<&str> = ids.iter().map(|id| &**id).collect();
    let days = history.statistics(&all, START, end, Period::Day, &Zone::utc());
    for (_, days) in &days {
        assert_eq!(days.len(), usize::try_from(DAYS)?);
        for (day, found) in (0_i32..).zip(days) {
            let mean = 12.35 + f64::from(day) / 10.0;
            assert!(
                (found.mean - mean).abs() < 0.01,
                "{day}: {} {mean}",
                found.mean
            );
        }
    }
    let line = history.line(&ids[0], START, end, 400);
    assert!(line.len() > 200 && line.len() <= 400);
    let opened = history.events(&[&door], START, end, usize::MAX);
    assert_eq!(opened.len(), 2 * usize::try_from(DAYS)? - 1);
    let first = history.last_change(&door, Some("on"), START + 2 * DAY);
    assert_eq!(first.map(|entry| entry.at), Some(START + DAY + 8 * HOUR));
    // In few files, and small.
    assert!(disk.names().len() < 100, "{:?}", disk.names().len());
    println!(
        "two years are {} bytes in {} files",
        disk.used(),
        disk.names().len()
    );
    assert!(disk.used() < 6_000_000, "{} bytes", disk.used());
    Ok(())
}
