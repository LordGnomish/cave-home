// SPDX-License-Identifier: Apache-2.0
//! A full disk, a damaged file, a wrong clock, a limit.

use super::disk::TestDisk;
use super::model::{Model, SMALL, START, compare, happenings, open, settings};
use super::questions::change;
use super::support::{Dice, TestResult};
use crate::store::history::{History, Sizes};
use crate::store::log::{Log, Op};
use crate::store::segment::{DAY, HOUR, Unreadable};
use crate::store::{Period, Settings, Zone};
use std::io::ErrorKind;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

/// `days` days of a home, each of them tidied.
fn days(history: &History, days: std::ops::Range<i64>, model: &mut Model) -> TestResult {
    for day in days {
        let mut dice = Dice::new(day.unsigned_abs());
        let from = START + day * DAY;
        for change in happenings(&mut dice, from, from + DAY) {
            model.add(&change);
            history.record(&[change]);
        }
        history.save()?;
        history.tidy(from + DAY + HOUR, true)?;
    }
    Ok(())
}

#[test]
fn a_full_disk_stops_the_writing_and_nothing_else() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    let mut model = Model::default();
    days(&history, 0..5, &mut model)?;
    disk.set_room(Some(disk.used() + 100));
    let from = START + 5 * DAY;
    let mut was_full = 0;
    for change in happenings(&mut Dice::new(1), from, from + 3 * DAY) {
        model.add(&change);
        let now = change.at + 1;
        assert_eq!(history.record(&[change]), 0);
        for result in [history.save(), history.tidy(now, true)] {
            if let Err(error) = result {
                assert_eq!(error.kind(), ErrorKind::StorageFull);
                was_full += 1;
            }
        }
    }
    assert!(was_full > 10);
    // Everything can be read meanwhile.
    compare(&history, &model, from + 3 * DAY)?;
    // Nothing is left half written on the disk.
    assert!(disk.names().iter().all(|name| !name.contains("unfinished")));
    disk.set_room(None);
    history.save()?;
    history.tidy(from + 3 * DAY + HOUR, true)?;
    drop(history);
    compare(&open(&disk)?, &model, from + 3 * DAY)
}

#[test]
fn when_the_disk_is_full_for_long_memory_has_an_end() -> TestResult {
    let disk = TestDisk::default();
    let sizes = Sizes { most: 100, ..SMALL };
    let history = History::on(Arc::new(disk.clone()), &settings(), sizes)?;
    disk.set_room(Some(0));
    let states = |from: i64| {
        let of = |n: i64| change("sensor.bath", START + n, &n.to_string());
        (from..from + 70).map(of).collect::<Vec<_>>()
    };
    assert_eq!(history.record(&states(0)), 0);
    assert_eq!(history.record(&states(70)), 40);
    assert!(history.save().is_err());
    disk.set_room(None);
    history.save()?;
    history.tidy(START + 1_000, true)?;
    assert_eq!(history.record(&states(140)), 0);
    history.save()?;
    drop(history);
    let states = open(&disk)?
        .states(&["sensor.bath"], START, START + DAY)
        .remove(0);
    assert_eq!(states.changes.len(), 170);
    Ok(())
}

#[test]
fn some_of_the_disk_stays_free() -> TestResult {
    let disk = TestDisk::default();
    disk.set_room(Some(1_000_000));
    let settings = Settings {
        keep_free: 999_000,
        ..settings()
    };
    let history = History::on(Arc::new(disk), &settings, SMALL)?;
    history.record(&[change("light.hall", START, "on")]);
    let error = history.save().err().map(|error| error.kind());
    assert_eq!(error, Some(ErrorKind::StorageFull));
    Ok(())
}

#[test]
fn a_damaged_file_costs_its_own_content_and_nothing_else() -> TestResult {
    let whole = TestDisk::default();
    let mut model = Model::default();
    days(&open(&whole)?, 0..14, &mut model)?;
    let history = open(&whole)?;
    history.record(&[change("light.hall", START + 14 * DAY, "on")]);
    history.save()?;
    drop(history);
    let names = whole.names();
    let kinds = ["log-", "detail-", "fiveminutes-", "hours-"];
    assert!(
        kinds
            .iter()
            .all(|kind| names.iter().any(|name| name.starts_with(kind)))
    );
    std::thread::scope(|scope| {
        let (whole, model) = (&whole, &model);
        let parts = names.chunks(names.len().div_ceil(4));
        let threads: Vec<_> = parts
            .map(|names| {
                scope.spawn(move || {
                    let mut names = names.iter();
                    names.try_for_each(|name| {
                        damage(whole, name, model).map_err(|error| error.to_string())
                    })
                })
            })
            .collect();
        for thread in threads {
            thread.join().map_err(|_| "a comparison failed")??;
        }
        Ok(())
    })
}

/// Damage the file `name` in several ways, and look at what is left.
fn damage(whole: &TestDisk, name: &str, model: &Model) -> TestResult {
    let mut dice = Dice::new(3);
    let content = whole.content(name).ok_or("no content")?;
    for round in 0..12 {
        let disk = whole.after_power_cut(&mut dice);
        let mut damaged = content.clone();
        match round {
            0 => damaged.clear(),
            1 => damaged.truncate(content.len() / 2),
            2 => damaged[3] ^= 1,
            _ => {
                // Something where there is something.
                let end = content.iter().rposition(|b| *b != 0).ok_or("empty")?;
                damaged[dice.index(end)] ^= 1 << dice.index(8);
            }
        }
        disk.put(name, &damaged);
        let history = open(&disk).map_err(|error| format!("{name} {round}: {error}"))?;
        // What was found of other days is right.
        let of_file = name
            .split('-')
            .nth(1)
            .and_then(|day| day.parse::<i64>().ok());
        let of_file = of_file.filter(|_| !name.starts_with("log"));
        let last = name
            .split('-')
            .nth(2)
            .and_then(|days| days.parse::<i64>().ok());
        let of_file = of_file.map(|first| first..first + last.unwrap_or(1));
        for tidied in [false, true] {
            history.know_until(START + 14 * DAY + HOUR);
            let now = START + 14 * DAY;
            for id in super::model::IDS {
                let found = history
                    .states(&[id], START + 12 * DAY, now)
                    .remove(0)
                    .changes;
                let expected = model.states(id, START + 12 * DAY, now);
                let is_other = |at: i64| {
                    of_file
                        .as_ref()
                        .is_none_or(|f| !f.contains(&at.div_euclid(DAY)))
                };
                let found: Vec<_> = found.into_iter().filter(|s| is_other(s.at)).collect();
                let expected: Vec<_> = expected.into_iter().filter(|s| is_other(s.at)).collect();
                assert_eq!(found, expected, "{name} {round} {tidied}");
                // And no state is claimed that was none.
                for hour in (0..14 * 24).step_by(7) {
                    let at = START + hour * HOUR + 1;
                    if let Some(found) = history.state_at(id, at).filter(|f| !f.is_average) {
                        let day = |at: i64| at.div_euclid(DAY);
                        let since = found.since;
                        let expected = model.standing(id, at).map(|s| s.since);
                        let same_day = of_file.as_ref().is_some_and(|f| f.contains(&day(at)));
                        assert!(
                            same_day || expected == Some(since),
                            "{name} {round} {tidied}: {id} at {at} {found:?} {expected:?}"
                        );
                    }
                }
            }
            history.tidy(START + 14 * DAY + HOUR, true)?;
        }
        // It is set aside under a name that says what it is, unless what
        // is damaged is not used for anything.
        let aside = format!("damaged-{name}");
        // Half a log is whole when the other half was empty.
        if round < 3 && !(round == 1 && name.starts_with("log")) {
            let is_there = disk.names().iter().any(|name| name == &aside);
            assert!(is_there, "{aside}: {:?}", disk.names());
        }
        // It never just goes.
        let is_kept = |known: &String| known == name || known == &aside;
        assert!(disk.names().iter().any(is_kept), "{name} {round}");
        // From then on it is as if it was not there.
        drop(history);
        let names = disk.names().len();
        open(&disk)?.tidy(START + 14 * DAY + HOUR, true)?;
        assert_eq!(disk.names().len(), names);
    }
    Ok(())
}

#[test]
fn a_file_of_a_newer_version_is_left_alone() -> TestResult {
    let disk = TestDisk::default();
    let mut model = Model::default();
    days(&open(&disk)?, 0..6, &mut model)?;
    let history = open(&disk)?;
    history.record(&[change("light.hall", START + 6 * DAY, "on")]);
    history.save()?;
    drop(history);
    disk.put("unfinished-99", b"");
    for name in disk.names() {
        if name.starts_with("unfinished") {
            continue;
        }
        let content = disk.content(&name).ok_or("no content")?;
        let mut newer = content.clone();
        newer[4] += 1;
        newer[6] -= 1;
        disk.put(&name, &newer);
        let before = disk.names();
        let refused = History::on(Arc::new(disk.clone()), &settings(), SMALL);
        assert!(matches!(refused, Err(Unreadable::Newer)), "{name}");
        assert_eq!(disk.names(), before);
        disk.put(&name, &content);
    }
    open(&disk)?;
    Ok(())
}

#[test]
fn the_oldest_details_go_first_when_there_is_a_limit() -> TestResult {
    let disk = TestDisk::default();
    let mut model = Model::default();
    let long = Settings {
        keep: crate::store::Keep {
            detail_days: 100,
            five_minutes_days: 100,
            hours_days: 100,
        },
        ..settings()
    };
    let history = History::on(Arc::new(disk.clone()), &long, SMALL)?;
    days(&history, 0..12, &mut model)?;
    drop(history);
    disk.put("damaged-detail-20000-1-0000000001", &[0; 100]);
    let count = |disk: &TestDisk, kind: &str| {
        disk.names()
            .iter()
            .filter(|name| name.starts_with(kind))
            .count()
    };
    let now = START + 12 * DAY + HOUR;
    let mut before = (1, 12, 12, 12);
    while before != (0, 0, 0, 0) {
        let limit = disk.used() - 1;
        let limited = Settings {
            limit,
            ..long.clone()
        };
        let history = History::on(Arc::new(disk.clone()), &limited, SMALL)?;
        history.tidy(now, true)?;
        assert!(disk.used() <= limit);
        let after = (
            count(&disk, "damaged"),
            count(&disk, "detail"),
            count(&disk, "fiveminutes"),
            count(&disk, "hours"),
        );
        // One kind after the other, and the oldest day first.
        let expected = match before {
            (1, a, b, c) => (0, a, b, c),
            (_, a @ 1.., b, c) => (0, a - 1, b, c),
            (_, _, b @ 1.., c) => (0, 0, b - 1, c),
            (_, _, _, c) => (0, 0, 0, c - 1),
        };
        assert_eq!(after, expected);
        if after.1 > 0 {
            let first = history
                .states(&["sensor.bath"], START, now)
                .remove(0)
                .changes;
            let gone = 12 - i64::try_from(after.1)?;
            assert!(
                first
                    .iter()
                    .filter(|s| s.value.number().is_some())
                    .nth(12)
                    .is_none_or(|s| s.at >= START + (gone - 6).max(0) * DAY)
            );
        }
        before = after;
    }
    Ok(())
}

#[test]
fn a_clock_that_was_wrong_is_put_right() -> TestResult {
    let disk = TestDisk::default();
    let mut model = Model::default();
    let history = open(&disk)?;
    days(&history, 0..4, &mut model)?;
    drop(history);
    let history = open(&disk)?;
    let real = START + 4 * DAY;
    for minute in 0..100_i64 {
        let states = change("sensor.bath", minute * 60_000, &minute.to_string());
        history.record(&[states]);
        history.save()?;
        // It goes to files of its own meanwhile, or stays in memory.
        if minute == 70 {
            history.tidy(minute * 60_000, false)?;
        }
    }
    history.shift(real);
    let after = change("sensor.bath", real + 100 * 60_000, "100");
    history.record(&[after]);
    history.save()?;
    let check = |history: &History, first: i64| {
        let found = history
            .states(&["sensor.bath"], real, real + DAY)
            .remove(0)
            .changes;
        let times = found
            .iter()
            .map(|s| (s.at - real) / 60_000)
            .collect::<Vec<_>>();
        assert_eq!(times, (first..=100).collect::<Vec<_>>());
        // What was there before is as it was.
        compare(history, &model, real)
    };
    // The first 71 were in a segment already.
    check(&history, 71)?;
    drop(history);
    check(&open(&disk)?, 71)
}

#[test]
fn a_record_that_was_written_twice_counts_once() -> TestResult {
    let disk = TestDisk::default();
    let numbers = Arc::new(AtomicU64::new(1));
    let new_log = |record| Log::new(Arc::new(disk.clone()), numbers.clone(), 2_048, record);
    let state = |at: i64| Op::State {
        entity: "sensor.bath".into(),
        at: START + at,
        value: crate::store::Value::Nothing,
    };
    let shift = Op::Shift { first: 1, by: 5 };
    let mut log = new_log(1);
    log.tell(state(10));
    log.write_out(0)?;
    // The disk has the second record and does not say so.
    log.tell(shift.clone());
    log.write_out(0)?;
    let mut log = new_log(2);
    log.tell(shift);
    log.tell(state(20));
    log.write_out(0)?;
    let states = open(&disk)?.states(&["sensor.bath"], START, START + DAY);
    let times: Vec<_> = states[0].changes.iter().map(|s| s.at - START).collect();
    assert_eq!(times, [15, 20]);
    Ok(())
}

#[test]
fn what_is_in_a_segment_is_not_taken_from_the_log_again() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    // As many as go to a segment before the day is over.
    let states = (0..60).map(|n| change("sensor.bath", START + n, &n.to_string()));
    history.record(&states.collect::<Vec<_>>());
    history.save()?;
    let logs = |disk: &TestDisk| -> Vec<String> {
        let names = disk.names().into_iter();
        names.filter(|name| name.starts_with("log-")).collect()
    };
    let [log] = &logs(&disk)[..] else {
        return Err("not one log".into());
    };
    let content = disk.content(log).ok_or("no content")?;
    history.tidy(START + HOUR, true)?;
    drop(history);
    assert_eq!(logs(&disk), [""; 0]);
    // The power failed before it was removed.
    disk.put(log, &content);
    open(&disk)?;
    assert_eq!(logs(&disk), [""; 0]);
    Ok(())
}

#[test]
fn files_that_were_written_for_nothing_are_removed() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    for day in 0..3 {
        history.record(&[change("light.hall", START + day * DAY, "on")]);
    }
    history.save()?;
    let before = disk.names();
    disk.set_broken(Some("detail-20441"));
    assert!(history.tidy(START + 3 * DAY + HOUR, true).is_err());
    assert_eq!(disk.names(), before);
    disk.set_broken(None);
    // There seems to be room, and there is not.
    disk.set_room(Some(disk.used() + 100));
    assert!(history.tidy(START + 3 * DAY + HOUR, true).is_err());
    assert_eq!(disk.names(), before);
    disk.set_room(None);
    history.tidy(START + 3 * DAY + HOUR, true)?;
    let states = history.states(&["light.hall"], START, START + 3 * DAY);
    assert_eq!(states[0].changes.len(), 3);
    Ok(())
}

#[test]
fn details_stay_until_their_averages_are_there() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    history.record(&[change("sensor.bath", START, "20")]);
    history.save()?;
    disk.set_broken(Some("hours-"));
    let now = START + 20 * DAY;
    history.know_until(now);
    assert!(history.tidy(now, true).is_err());
    let is_average = || {
        history
            .state_at("sensor.bath", START + 1)
            .map(|s| s.is_average)
    };
    assert_eq!(is_average(), Some(false));
    disk.set_broken(None);
    history.tidy(now, true)?;
    assert_eq!(is_average(), Some(true));
    Ok(())
}

#[test]
fn nobody_knows_what_was_after_a_day_that_is_damaged() -> TestResult {
    let disk = TestDisk::default();
    let door = "binary_sensor.door";
    let history = open(&disk)?;
    history.record(&[change(door, START, "on")]);
    history.record(&[change(door, START + DAY + DAY / 2, "off")]);
    history.save()?;
    history.tidy(START + 2 * DAY + HOUR, true)?;
    let bath = change("sensor.bath", START + 2 * DAY + HOUR, "20");
    history.record(&[bath]);
    history.save()?;
    drop(history);
    for name in disk.names() {
        if name.contains("-20441-") {
            disk.put(&name, b"damaged");
        }
    }
    let history = open(&disk)?;
    let state = |history: &History, at: i64| {
        let state = history.state_at(door, START + at);
        state.map(|state| state.value.to_string())
    };
    for _ in 0..2 {
        // It was on the day before, and may have been anything since.
        assert_eq!(state(&history, DAY - 1).as_deref(), Some("on"));
        assert_eq!(state(&history, DAY + 1), None);
        assert_eq!(state(&history, 2 * DAY + 2 * HOUR), None);
        history.tidy(START + 3 * DAY + HOUR, true)?;
    }
    Ok(())
}

#[test]
fn what_comes_late_is_the_state_on_the_days_after_it() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    let door = "binary_sensor.door";
    history.record(&[change(door, START, "on")]);
    for day in 0..3 {
        history.record(&[change("light.hall", START + day * DAY, "on")]);
    }
    let now = START + 3 * DAY + HOUR;
    history.tidy(now, true)?;
    history.record(&[change(door, START + HOUR, "off")]);
    history.tidy(now, true)?;
    let state = history.state_at(door, START + 2 * DAY + HOUR);
    assert_eq!(state.map(|state| state.since), Some(START + HOUR));
    Ok(())
}

#[test]
fn files_are_put_together_only_where_there_is_much_more_room() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    let mut n = 0;
    let mut some = |history: &History| {
        let states = (0..60).map(|_| {
            n += 1;
            change("sensor.bath", START + n, &n.to_string())
        });
        history.record(&states.collect::<Vec<_>>());
        history.save()
    };
    for _ in 0..7 {
        some(&history)?;
        history.tidy(START + HOUR, true)?;
    }
    some(&history)?;
    let details = |disk: &TestDisk| {
        let names = disk.names().into_iter();
        names.filter(|name| name.starts_with("detail")).count()
    };
    assert_eq!(details(&disk), 7);
    // Enough for the eighth, which is a log less, and for one of them all.
    disk.set_room(Some(disk.used() + 3_000));
    let error = history.tidy(START + HOUR, true).err().map(|e| e.kind());
    assert_eq!((error, details(&disk)), (Some(ErrorKind::StorageFull), 8));
    disk.set_room(None);
    history.tidy(START + HOUR, true)?;
    assert_eq!(details(&disk), 1);
    Ok(())
}

#[test]
fn a_log_that_is_damaged_in_its_middle_is_set_aside_when_its_content_is_elsewhere() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    for (at, state) in [(0, "on"), (1, "off"), (2, "on")] {
        history.record(&[change("light.hall", START + at, state)]);
        history.save()?;
    }
    drop(history);
    let name = disk.names().pop().ok_or("no log")?;
    let mut content = disk.content(&name).ok_or("no content")?;
    // The second record begins with the second mark.
    let marks = content.windows(2).enumerate();
    let mut marks = marks.filter(|(_, mark)| *mark == [0xCA, 0x5E]);
    let (at, _) = marks.nth(1).ok_or("no second record")?;
    drop(marks);
    content[at + 8] ^= 1;
    disk.put(&name, &content);
    let history = open(&disk)?;
    for _ in 0..2 {
        let states = history.states(&["light.hall"], START, START + DAY);
        let times = states[0].changes.iter().map(|s| s.at - START);
        assert_eq!(times.collect::<Vec<_>>(), [0, 2]);
        history.tidy(START + DAY + HOUR, true)?;
    }
    assert!(disk.names().contains(&format!("damaged-{name}")));
    Ok(())
}

#[test]
fn only_what_happened_since_the_start_moves_with_the_clock() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    history.record(&[change("light.hall", START, "on")]);
    history.begin()?;
    history.record(&[change("light.hall", START + 10, "off")]);
    history.shift(1_000);
    history.save()?;
    let check = |history: &History| {
        let states = history.states(&["light.hall"], START, START + DAY);
        let times = states[0].changes.iter().map(|s| s.at - START);
        assert_eq!(times.collect::<Vec<_>>(), [0, 1_010]);
    };
    check(&history);
    drop(history);
    check(&open(&disk)?);
    Ok(())
}

#[test]
fn nothing_goes_because_of_its_age_when_nobody_is_sure_of_the_time() -> TestResult {
    let disk = TestDisk::default();
    let mut model = Model::default();
    let history = open(&disk)?;
    days(&history, 0..3, &mut model)?;
    let before = history.states(&["sensor.bath"], START, START + 3 * DAY);
    history.tidy(START + 9_000 * DAY, false)?;
    let states = || history.states(&["sensor.bath"], START, START + 3 * DAY);
    assert_eq!(states(), before);
    history.tidy(START + 9_000 * DAY, true)?;
    assert_eq!(states()[0].changes, []);
    Ok(())
}

#[test]
fn reading_goes_on_while_the_files_change() -> TestResult {
    let history = open(&TestDisk::default())?;
    let count = 4_000_i64;
    let last = std::sync::atomic::AtomicI64::new(0);
    let (history, last) = (&history, &last);
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || -> std::io::Result<()> {
            for n in 0..count {
                let at = START + n * 120_000;
                history.record(&[change(
                    "light.hall",
                    at,
                    if n % 2 == 0 { "on" } else { "off" },
                )]);
                last.store(n + 1, std::sync::atomic::Ordering::SeqCst);
                history.know_until(at);
                if n % 10 == 0 {
                    history.save()?;
                    history.tidy(at, true)?;
                }
            }
            Ok(())
        });
        let mut looks = 0;
        while !writer.is_finished() || looks < 3 {
            let written = last.load(std::sync::atomic::Ordering::SeqCst);
            let states = history
                .states(&["light.hall"], START, i64::MAX)
                .remove(0)
                .changes;
            assert!(
                i64::try_from(states.len())? >= written,
                "{} of {written}",
                states.len()
            );
            assert!(states.windows(2).all(|w| w[1].at - w[0].at == 120_000));
            looks += 1;
        }
        writer.join().map_err(|_| "the writer has failed")??;
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    let days = history.statistics(&["light.hall"], START, i64::MAX, Period::Day, &Zone::utc());
    assert_eq!(days[0].1, []);
    Ok(())
}

/// Two days of a door, in two files that are to become one with its averages.
fn two_files(disk: &TestDisk) -> Result<(History, Vec<String>), Box<dyn std::error::Error>> {
    let history = open(disk)?;
    for (hour, state) in [(0, "on"), (1, "off")] {
        let at = START + hour * HOUR;
        history.record(&[
            change("binary_sensor.door", at, state),
            change("light.gone", at, "on"),
        ]);
        // The memory goes to a file with it.
        history.remove("light.gone")?;
    }
    let mut names = disk.names();
    names.retain(|name| name.starts_with("detail-"));
    assert_eq!(names.len(), 2);
    Ok((history, names))
}

fn door(history: &History) -> usize {
    let states = history.states(&["binary_sensor.door"], 0, START + DAY);
    states[0].changes.len()
}

#[test]
fn what_the_disk_does_not_read_for_a_moment_is_not_lost() -> TestResult {
    let disk = TestDisk::default();
    let (history, names) = two_files(&disk)?;
    let now = START + 2 * DAY;
    history.know_until(now);
    disk.set_broken(Some(&names[0]));
    assert_eq!(door(&history), 1);
    for _ in 0..3 {
        assert!(history.tidy(now, true).is_err());
        assert!(names.iter().all(|name| disk.names().contains(name)));
    }
    disk.set_broken(None);
    assert_eq!(door(&history), 2);
    history.tidy(now, true)?;
    assert_eq!(door(&history), 2);
    let names = disk.names();
    assert!(
        names.iter().all(|name| !name.contains("damaged")),
        "{names:?}"
    );
    assert!(
        names.iter().any(|name| name.starts_with("hours-")),
        "{names:?}"
    );
    drop(history);
    assert_eq!(door(&open(&disk)?), 2);
    Ok(())
}

/// Two days in memory become two files, and the disk does not read the second
/// one again. After a power cut it says no more that the logs are in it.
#[test]
fn a_file_that_was_given_up_replaces_nothing_after_a_power_cut() -> TestResult {
    for seed in 0..40 {
        let disk = TestDisk::default();
        let history = open(&disk)?;
        history.record(&[
            change("binary_sensor.door", START, "on"),
            change("binary_sensor.door", START + DAY, "off"),
        ]);
        history.save()?;
        let second = format!("detail-{}-", START.div_euclid(DAY) + 1);
        disk.set_broken(Some(&second));
        assert!(history.tidy(START + DAY + HOUR, true).is_err());
        let history = open(&disk.after_power_cut(&mut Dice::new(seed)))?;
        let states = history.states(&["binary_sensor.door"], 0, i64::MAX);
        assert_eq!(states[0].changes.len(), 2, "{seed}");
    }
    Ok(())
}

#[test]
fn what_the_disk_never_reads_does_not_hold_up_the_rest() -> TestResult {
    let disk = TestDisk::default();
    let (history, names) = two_files(&disk)?;
    let now = START + 2 * DAY;
    history.know_until(now);
    disk.set_broken(Some(&names[0]));
    let mut tries = 1;
    while history.tidy(now, true).is_err() {
        tries += 1;
        assert!(tries < 100);
    }
    assert_eq!(tries, 10);
    assert_eq!(door(&history), 1);
    let names = disk.names();
    assert!(
        names.iter().any(|name| name.starts_with("hours-")),
        "{names:?}"
    );
    assert!(
        names.iter().any(|name| name.contains("damaged")),
        "{names:?}"
    );
    Ok(())
}

#[test]
fn a_file_that_somebody_has_removed_does_not_keep_the_others() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    days(&history, 0..4, &mut Model::default())?;
    let details = || -> Vec<String> {
        let names = disk.names().into_iter();
        names.filter(|name| name.starts_with("detail-")).collect()
    };
    let first = details().into_iter().next().ok_or("no details")?;
    crate::store::disk::Disk::remove(&disk, &first)?;
    let later = START + 60 * DAY;
    history.know_until(later);
    history.tidy(later, true)?;
    let left = details();
    let of_then = |name: &&String| (20_440..20_444).any(|day| name.contains(&day.to_string()));
    assert_eq!(left.iter().filter(of_then).count(), 0, "{left:?}");
    Ok(())
}
