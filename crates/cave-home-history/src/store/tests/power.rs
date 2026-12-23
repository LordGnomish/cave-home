// SPDX-License-Identifier: Apache-2.0
//! A power cut at every single step of the disk.

use super::disk::TestDisk;
use super::model::{Model, START, compare, happenings, open};
use super::support::{Dice, TestResult};
use crate::store::segment::DAY;
use crate::store::value::Change;
use std::error::Error;

/// How many days the home runs, which is long enough for every kind of file
/// to be written, put together and removed.
const DAYS: i64 = 16;

/// What happens on the days, in parts that are each saved at once.
fn days() -> Vec<(i64, Vec<Vec<Change>>)> {
    let mut dice = Dice::new(77);
    let day = |day| {
        let from = START + day * DAY;
        let changes = happenings(&mut dice, from, from + DAY);
        let parts = changes.chunks(4).map(<[Change]>::to_vec).collect();
        (from + DAY, parts)
    };
    (0..DAYS).map(day).collect()
}

/// Where a run was interrupted: in which day, and how many of its parts were
/// saved.
type Place = (usize, usize);

/// Go on from `place`. Returns where the power failed.
fn run(
    disk: &TestDisk,
    days: &[(i64, Vec<Vec<Change>>)],
    place: Place,
    model: &mut Model,
) -> Result<Option<Place>, Box<dyn Error>> {
    let mut saved = place.1;
    let history = match open(disk) {
        Ok(history) => history,
        Err(_) if disk.is_off() => return Ok(Some(place)),
        Err(error) => return Err(error),
    };
    for (day, (end, parts)) in days.iter().enumerate().skip(place.0) {
        for (number, part) in parts.iter().enumerate().skip(saved) {
            history.record(part);
            match history.save() {
                Ok(()) => part.iter().for_each(|change| model.add(change)),
                Err(_) if disk.is_off() => return Ok(Some((day, number))),
                Err(error) => return Err(error.into()),
            }
        }
        saved = 0;
        match history.tidy(end + DAY / 2, true) {
            Ok(()) => {}
            Err(_) if disk.is_off() => return Ok(Some((day, parts.len()))),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(None)
}

/// Have the power fail in the operation `number`, look at what is there then,
/// and go on to the end.
fn power_cut(number: u64, days: &[(i64, Vec<Vec<Change>>)]) -> Result<bool, Box<dyn Error>> {
    let disk = TestDisk::default();
    disk.fail_at(number);
    let mut model = Model::default();
    let Some(place) = run(&disk, days, (0, 0), &mut model)? else {
        return Ok(false);
    };
    let mut dice = Dice::new(number);
    let mut disk = disk.after_power_cut(&mut dice);
    // It may fail again while the store is putting itself in order.
    if dice.once_in(2) {
        disk.fail_at(1 + number % 7);
        let _ = open(&disk).map(|history| history.tidy(days[place.0].0, true));
        disk = disk.after_power_cut(&mut dice);
    }
    let history = open(&disk)?;
    // What was saved is there. What was being saved may be.
    let mut with_last = model.clone();
    if let Some(part) = days[place.0].1.get(place.1) {
        let last = part
            .last()
            .map(|change| (change.entity_id.clone(), change.at));
        let (id, at) = last.ok_or("an empty part")?;
        let found = history.states(&[&id], at, at + 1);
        if !found[0].changes.is_empty() {
            for change in part {
                with_last.add(change);
            }
        }
    }
    let now = with_last.0.values().filter_map(|s| s.keys().last()).max();
    let now = now.map_or(START, |last| last + 1);
    // The days that were over were known to be over.
    let over = place.0 + usize::from(place.1 == days[place.0].1.len());
    let now = now.max(over.checked_sub(1).map_or(START, |day| days[day].0));
    compare(&history, &with_last, now)?;
    assert!(disk.names().iter().all(|name| !name.contains("damaged")));
    drop(history);
    let end = run(&disk, days, place, &mut model)?;
    assert_eq!(end, None);
    compare(&open(&disk)?, &model, START + DAYS * DAY)?;
    Ok(true)
}

#[test]
fn a_power_cut_at_any_moment_costs_only_what_was_not_saved() -> TestResult {
    let days = days();
    let workers = 4;
    let results = std::thread::scope(|scope| {
        let work = |worker| {
            let days = &days;
            move || -> Result<u64, String> {
                for number in (1 + worker..).step_by(workers) {
                    let went_on = power_cut(number, days);
                    if !went_on.map_err(|error| format!("operation {number}: {error}"))? {
                        return Ok(number);
                    }
                }
                Ok(0)
            }
        };
        let threads: Vec<_> = (0..workers as u64).map(|w| scope.spawn(work(w))).collect();
        let mut results = Vec::new();
        for thread in threads {
            results.push(thread.join().map_err(|_| "a comparison failed"));
        }
        results
    });
    for result in results {
        // There was something to interrupt.
        assert!(result?? > 300);
    }
    Ok(())
}
