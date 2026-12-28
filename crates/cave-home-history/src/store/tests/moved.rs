// SPDX-License-Identifier: Apache-2.0
//! A history that is taken out, or goes on under another id.

use super::disk::TestDisk;
use super::model::{Model, START, compare, happenings, open};
use super::questions::change;
use super::support::{Dice, TestResult};
use crate::store::history::History;
use crate::store::segment::{DAY, HOUR};
use crate::store::zone::{Period, Zone};
use std::error::Error;

const OLD: &str = "sensor.bath";
const NEW: &str = "sensor.shower";
const DAYS: i64 = 12;

/// Some days of a home, in files of every kind, with something in memory, and
/// an attribute of the thermometer.
fn days(disk: &TestDisk) -> Result<History, Box<dyn Error>> {
    let history = open(disk)?;
    let mut dice = Dice::new(8);
    for day in 0..DAYS {
        let from = START + day * DAY;
        history.record(&happenings(&mut dice, from, from + DAY));
        history.record(&[change("sensor.bath#battery_level", from, &day.to_string())]);
        history.save()?;
        if day < DAYS - 1 {
            history.tidy(from + DAY + HOUR, true)?;
        }
    }
    history.know_until(START + DAYS * DAY);
    Ok(history)
}

/// All that can be asked about the entity `id`.
fn all(history: &History, id: &str) -> String {
    let end = START + DAYS * DAY;
    let part = format!("{id}#battery_level");
    let states = |id: &str| {
        let states = history.states(&[id], 0, end).remove(0);
        (states.before, states.changes)
    };
    let utc = Zone::utc();
    let statistics = history.statistics(&[id], START, end, Period::Hour, &utc);
    let name = history.described(id, end);
    format!(
        "{:?} {:?} {:?} {name:?} {:?}",
        states(id),
        states(&part),
        statistics[0].1,
        history.attributes(id)
    )
}

fn is_in_files(disk: &TestDisk, id: &str) -> bool {
    let has = |content: Vec<u8>| content.windows(id.len()).any(|part| part == id.as_bytes());
    let names = disk.names().into_iter();
    names.filter_map(|name| disk.content(&name)).any(has)
}

#[test]
fn an_entity_with_another_id_keeps_its_history() -> TestResult {
    let disk = TestDisk::default();
    let history = days(&disk)?;
    let before = all(&history, OLD);
    assert!(before.contains("battery_level"));
    history.rename(OLD, NEW)?;
    assert_eq!(all(&history, NEW), before);
    let ids: Vec<_> = history
        .entities()
        .into_iter()
        .map(|e| e.entity_id)
        .collect();
    assert!(ids.iter().any(|id| &**id == NEW) && ids.iter().all(|id| &**id != OLD));
    assert!(history.state_at(OLD, START + 5 * DAY).is_none());
    drop(history);
    let history = open(&disk)?;
    history.know_until(START + DAYS * DAY);
    assert_eq!(all(&history, NEW), before);
    // And goes on.
    let at = START + DAYS * DAY;
    history.record(&[change(NEW, at, "12.5")]);
    history.know_until(at + HOUR);
    history.tidy(at + DAY + HOUR, true)?;
    let found = history.state_at(NEW, at + 1).map(|s| s.value.to_string());
    assert_eq!(found.as_deref(), Some("12.5"));
    Ok(())
}

#[test]
fn a_history_that_is_taken_out_is_in_no_file() -> TestResult {
    let disk = TestDisk::default();
    let history = days(&disk)?;
    let other = all(&history, "sensor.energy");
    assert!(is_in_files(&disk, OLD));
    history.remove(OLD)?;
    assert!(!is_in_files(&disk, OLD));
    let nothing = |history: &History| {
        let states = history.states(&[OLD], 0, i64::MAX).remove(0);
        states.changes.is_empty()
            && states.before.is_none()
            && history.attributes(OLD).is_empty()
            && history.entities().iter().all(|e| &*e.entity_id != OLD)
    };
    assert!(nothing(&history));
    assert_eq!(all(&history, "sensor.energy"), other);
    drop(history);
    let history = open(&disk)?;
    history.know_until(START + DAYS * DAY);
    assert!(nothing(&history));
    assert_eq!(all(&history, "sensor.energy"), other);
    // What is said later is a new history.
    history.record(&[change(OLD, START + DAYS * DAY, "1")]);
    let states = history.states(&[OLD], 0, i64::MAX).remove(0).changes;
    assert_eq!(states.len(), 1);
    history.save()?;
    drop(history);
    let states = open(&disk)?.states(&[OLD], 0, i64::MAX).remove(0).changes;
    assert_eq!(states.len(), 1);
    // One that nobody knows is no error.
    open(&disk)?.remove("sensor.none")?;
    Ok(())
}

#[test]
fn two_histories_under_one_id_become_one() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    let at = |day: i64, hour: i64| START + day * DAY + hour * HOUR;
    history.record(&[
        change("light.new", at(0, 1), "on"),
        change("light.new", at(0, 2), ""),
        change("light.old", at(0, 5), "off"),
        change("light.old", at(3, 0), "on"),
    ]);
    history.tidy(at(3, 1), true)?;
    history.rename("light.old", "light.new")?;
    let states = history
        .states(&["light.new"], 0, i64::MAX)
        .remove(0)
        .changes;
    let told: Vec<_> = states.iter().map(|s| s.value.to_string()).collect();
    assert_eq!(told, ["on", "", "off", "on"]);
    let found = history.state_at("light.new", at(2, 5));
    assert_eq!(found.map(|s| s.value.to_string()).as_deref(), Some("off"));
    // The later state counts, on the days after it as well.
    history.record(&[change("light.third", at(4, 0), "on")]);
    history.record(&[
        change("light.new", at(4, 1), "off"),
        change("light.hall", at(6, 0), "on"),
    ]);
    history.tidy(at(7, 1), true)?;
    history.rename("light.third", "light.new")?;
    let found = history.state_at("light.new", at(6, 5));
    assert_eq!(found.map(|s| s.value.to_string()).as_deref(), Some("off"));
    Ok(())
}

/// Many that go one after the other are one change of the files, and not one
/// for each of them.
#[test]
fn those_that_are_taken_out_together_cost_the_files_once() -> TestResult {
    let disk = TestDisk::default();
    let history = days(&disk)?;
    let other = all(&history, "sensor.energy");
    let end = START + DAYS * DAY;
    let id = |number: usize| format!("text.note_{number}");
    let texts: Vec<_> = (0..200).map(|n| change(&id(n), end, "a poem")).collect();
    history.record(&texts);
    history.save()?;
    let segments = |disk: &TestDisk| {
        let mut names = disk.names();
        names.retain(|name| !name.starts_with("log-"));
        names
    };
    let names = segments(&disk);
    let before = disk.counts();
    for number in 0..200 {
        history.take_out(&id(number));
        history.save()?;
        let states = history.states(&[&id(number)], 0, i64::MAX).remove(0);
        assert_eq!(states.changes.len(), 0);
    }
    history.take_out("text.none");
    assert_eq!(segments(&disk), names);
    let written = disk.counts().bytes - before.bytes;
    assert!(written < 200 * 100, "{written}");
    assert!(is_in_files(&disk, "a poem"));

    // The power goes: the next start does what was left.
    let after = disk.after_power_cut(&mut Dice::new(1));
    let again = open(&after)?;
    assert!(!is_in_files(&after, "a poem"));
    again.know_until(end);
    assert_eq!(all(&again, "sensor.energy"), other);
    drop(again);

    let logs = |disk: &TestDisk| {
        disk.names()
            .iter()
            .filter(|n| n.starts_with("log-"))
            .count()
    };
    let before = disk.counts();
    history.finish()?;
    assert!(!is_in_files(&disk, "a poem"));
    assert!(logs(&disk) <= 1);
    assert_eq!(all(&history, "sensor.energy"), other);
    // It is the same again when there is nothing to do.
    let done = disk.counts();
    assert!(done.operations > before.operations);
    history.finish()?;
    assert_eq!(disk.counts(), done);
    Ok(())
}

#[test]
fn a_power_cut_while_it_moves_leaves_it_whole_under_one_id() -> TestResult {
    let whole = TestDisk::default();
    let history = days(&whole)?;
    let old = all(&history, OLD);
    let other = all(&history, "sensor.energy");
    drop(history);
    let mut cuts = 0;
    for removes in [false, true] {
        for number in 1.. {
            let mut dice = Dice::new(number);
            let disk = whole.after_power_cut(&mut dice);
            let history = open(&disk)?;
            disk.fail_at(number);
            let moved = if removes {
                history.remove(OLD)
            } else {
                history.rename(OLD, NEW)
            };
            drop(history);
            if moved.is_ok() && !disk.is_off() {
                break;
            }
            cuts += 1;
            let disk = disk.after_power_cut(&mut dice);
            let history = open(&disk)?;
            history.know_until(START + DAYS * DAY);
            let nothing = all(&history, "sensor.none");
            let (at_old, at_new) = (all(&history, OLD), all(&history, NEW));
            let is_done = if removes {
                nothing.clone()
            } else {
                old.clone()
            };
            let is_before = at_old == old && at_new == nothing;
            let is_after = at_old == nothing && (removes || at_new == is_done);
            assert!(
                is_before || is_after,
                "{removes} {number}:\n{at_old}\n{at_new}\n{old}"
            );
            assert_eq!(all(&history, "sensor.energy"), other, "{removes} {number}");
            assert!(is_before || !is_in_files(&disk, OLD), "{removes} {number}");
        }
    }
    assert!(cuts > 60, "{cuts}");
    Ok(())
}

#[test]
fn one_that_was_all_there_was_does_not_come_back_after_a_power_cut() -> TestResult {
    for number in 1.. {
        let disk = TestDisk::default();
        let history = open(&disk)?;
        // In two logs, and in no other file.
        history.record(&[change(OLD, START, "20")]);
        history.begin()?;
        history.record(&[change(OLD, START + 1, "21")]);
        history.save()?;
        disk.fail_at(number);
        let removed = history.remove(OLD);
        drop(history);
        if removed.is_ok() && !disk.is_off() {
            assert!(number > 5);
            return Ok(());
        }
        for seed in 0..8 {
            let after = disk.after_power_cut(&mut Dice::new(seed));
            let states = open(&after)?.states(&[OLD], 0, i64::MAX).remove(0).changes;
            assert!(matches!(states.len(), 0 | 2), "{number} {seed}: {states:?}");
        }
    }
    Ok(())
}

#[test]
fn another_one_with_the_earlier_id_is_not_moved() -> TestResult {
    for number in 1.. {
        let disk = TestDisk::default();
        let history = days(&disk)?;
        disk.set_broken(Some("unfinished"));
        assert!(history.rename(OLD, NEW).is_err());
        disk.set_broken(None);
        // It happens on two days, so in two files.
        let day = |day: i64| START + (DAYS + day) * DAY;
        history.record(&[change(OLD, day(0), "1"), change(OLD, day(1), "2")]);
        history.save()?;
        disk.fail_at(number);
        let done = history.tidy(day(1) + HOUR, true);
        drop(history);
        if done.is_ok() && !disk.is_off() {
            return Ok(());
        }
        let history = open(&disk.after_power_cut(&mut Dice::new(number)))?;
        let count = |id: &str| history.states(&[id], day(0), i64::MAX)[0].changes.len();
        assert_eq!((count(OLD), count(NEW)), (2, 0), "{number}");
    }
    Ok(())
}

#[test]
fn what_was_set_aside_goes_with_a_history_that_is_taken_out() -> TestResult {
    let disk = TestDisk::default();
    let history = days(&disk)?;
    let aside = "damaged-detail-20000-1-0000000001";
    disk.put(aside, OLD.as_bytes());
    history.rename("light.hall", "light.stairs")?;
    assert!(disk.names().iter().any(|name| name == aside));
    history.remove(OLD)?;
    assert!(!is_in_files(&disk, OLD));
    Ok(())
}

#[test]
fn what_cannot_be_moved_now_is_moved_later() -> TestResult {
    let disk = TestDisk::default();
    let history = days(&disk)?;
    let before = all(&history, OLD);
    // The names of the new files are not known: no new file can be made.
    disk.set_broken(Some("unfinished"));
    assert!(history.rename(OLD, NEW).is_err());
    disk.set_broken(None);
    history.tidy(START + DAYS * DAY, true)?;
    assert_eq!(all(&history, NEW), before);
    assert!(!is_in_files(&disk, "sensor.bath"));
    Ok(())
}

#[test]
fn the_others_stay_as_they_were() -> TestResult {
    let disk = TestDisk::default();
    let mut model = Model::default();
    let history = open(&disk)?;
    let mut dice = Dice::new(3);
    for day in 0..DAYS {
        let from = START + day * DAY;
        for change in happenings(&mut dice, from, from + DAY) {
            model.add(&change);
            history.record(&[change]);
        }
        history.record(&[change("light.other", from, "on")]);
        history.save()?;
        history.tidy(from + DAY + HOUR, true)?;
        history.rename("light.other", "light.third")?;
        history.remove("light.third")?;
    }
    compare(&history, &model, START + DAYS * DAY)
}
