// SPDX-License-Identifier: Apache-2.0
//! Averages after changes that come late or move, moves that have to wait,
//! and days that agree with the day before.

use super::disk::TestDisk;
use super::model::{IDS, Model, START, compare, happenings, open};
use super::more::{days, home, of_class};
use super::questions::change;
use super::support::{Dice, TestResult};
use crate::store::history::History;
use crate::store::page::Span;
use crate::store::segment::{DAY, HOUR};
use crate::store::value::{Change, Description, Entry, Number, Value};
use crate::store::window::{Meter, Rule, Sum, Window, windows_of};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const METER: &str = "sensor.energy";

fn is(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// By how much the meter has grown on each day.
fn growth(history: &History, id: &str, to: i64) -> Vec<f64> {
    days(history, id, to).iter().map(|day| day.growth).collect()
}

fn told(history: &History, id: &str) -> Vec<String> {
    let states = history.states(&[id], 0, i64::MAX).remove(0).changes;
    states.iter().map(|s| s.value.to_string()).collect()
}

fn has(disk: &TestDisk, text: &str) -> bool {
    let mut contents = disk.names().into_iter().filter_map(|n| disk.content(&n));
    contents.any(|content| content.windows(text.len()).any(|w| w == text.as_bytes()))
}

// ---- directions -----------------------------------------------------------

#[test]
fn a_direction_of_which_the_agreement_is_not_known_counts_whole() {
    let number = |digits| Number::decimal(digits, 0);
    let window = |start, mean| Window {
        start,
        covered: 100,
        changes: 1,
        mean: number(mean),
        smallest: number(mean),
        largest: number(mean),
        growth: number(0),
    };
    let mut sum = Sum::new(Meter::Angle);
    sum.add(&window(0, 92));
    assert!(sum.mean().is_some_and(|mean| is(mean, 92.0)));
    sum.add(&window(100, 94));
    assert!(sum.mean().is_some_and(|mean| is(mean, 93.0)));
    // One from opposite sides is known to say nothing.
    let states = [("0", 0), ("180", 50)].map(|(state, at)| change("a", at, state));
    let states = states.map(|c| Entry {
        at: c.at,
        value: c.value,
    });
    let windows = windows_of(None, &states, (0, 100), 100, &Rule::from(Meter::Angle));
    let mut sum = Sum::new(Meter::Angle);
    sum.add(&windows[0]);
    sum.add(&window(100, 45));
    let mean = sum.mean().unwrap_or(-1.0);
    assert!((mean - 45.0).abs() < 0.01, "{mean}");
}

#[test]
fn a_direction_keeps_its_average_when_its_class_comes_or_goes() -> TestResult {
    let history = home(&TestDisk::default(), "UTC")?;
    let at = |day: i64| START + day * DAY;
    history.record(&[
        change("sensor.wind", START, "92"),
        of_class("measurement_angle", change("sensor.gust", START, "92")),
    ]);
    history.tidy(at(4), true)?;
    history.record(&[
        of_class("measurement_angle", change("sensor.wind", at(4), "93")),
        of_class("measurement", change("sensor.gust", at(4), "93")),
    ]);
    history.know_until(at(5));
    for later in [5, 40] {
        history.tidy(at(later) + HOUR, true)?;
        history.know_until(at(5));
        for id in ["sensor.wind", "sensor.gust"] {
            let days = days(&history, id, at(5));
            let means: Vec<f64> = days.iter().map(|day| day.mean).collect();
            assert!(is(means[1], 92.0) && is(means[4], 93.0), "{id}: {means:?}");
            assert!(days.iter().all(|day| is(day.growth, 0.0)), "{id}: {days:?}");
        }
    }
    Ok(())
}

// ---- a day counts once ----------------------------------------------------

/// A day on which the meter goes from 10 to 20, closed, with a lamp.
fn a_closed_day(disk: &TestDisk) -> Result<History, Box<dyn std::error::Error>> {
    let history = open(disk)?;
    history.record(&[
        of_class("total_increasing", change(METER, START + HOUR, "10")),
        change("light.hall", START + HOUR, "on"),
        change("light.stairs", START + HOUR, "on"),
        change(METER, START + 5 * HOUR, "20"),
    ]);
    history.tidy(START + DAY + HOUR, true)?;
    history.know_until(START + DAY + HOUR);
    Ok(history)
}

fn averages(disk: &TestDisk) -> usize {
    let names = disk.names().into_iter();
    names.filter(|name| name.starts_with("hours-")).count()
}

#[test]
fn a_day_counts_once_when_something_comes_late_after_a_move() -> TestResult {
    for removes in [false, true] {
        let disk = TestDisk::default();
        let history = a_closed_day(&disk)?;
        for id in ["light.hall", "light.stairs"] {
            if removes {
                history.remove(id)?;
            } else {
                history.rename(id, &format!("{id}_2"))?;
            }
        }
        history.record(&[change(METER, START + 3 * HOUR, "15")]);
        history.tidy(START + DAY + 2 * HOUR, true)?;
        assert_eq!(averages(&disk), 1, "{removes}");
        let found = growth(&history, METER, START + DAY);
        assert!(is(found[0], 10.0), "{removes}: {found:?}");
    }
    Ok(())
}

#[test]
fn a_day_counts_once_when_its_averages_could_not_be_written_at_first() -> TestResult {
    let disk = TestDisk::default();
    let history = a_closed_day(&disk)?;
    for (hour, state) in [(3, "15"), (4, "16")] {
        history.record(&[change(METER, START + hour * HOUR, state)]);
        // The details are written, and the averages are not.
        disk.set_broken(Some("hours-"));
        assert!(history.tidy(START + DAY + 2 * HOUR, true).is_err());
        disk.set_broken(None);
    }
    history.tidy(START + DAY + 2 * HOUR, true)?;
    assert_eq!(averages(&disk), 1);
    let found = growth(&history, METER, START + DAY);
    assert!(is(found[0], 10.0), "{found:?}");
    Ok(())
}

#[test]
fn a_day_counts_once_when_a_file_of_it_was_repaired() -> TestResult {
    let disk = TestDisk::default();
    drop(a_closed_day(&disk)?);
    // The first block is that of one of the lamps.
    let name = disk.names().into_iter().find(|n| n.starts_with("detail-"));
    let name = name.ok_or("no details")?;
    let mut content = disk.content(&name).ok_or("no content")?;
    content[9] ^= 0xFF;
    disk.put(&name, &content);
    let history = open(&disk)?;
    for id in ["light.hall", "light.stairs"] {
        assert!(told(&history, id).len() < 2);
    }
    history.tidy(START + DAY + HOUR, true)?;
    history.record(&[change(METER, START + 3 * HOUR, "15")]);
    history.know_until(START + DAY + HOUR);
    history.tidy(START + DAY + 2 * HOUR, true)?;
    assert_eq!(averages(&disk), 1);
    let found = growth(&history, METER, START + DAY);
    assert!(is(found[0], 10.0), "{found:?}");
    Ok(())
}

// ---- moves that wait ------------------------------------------------------

/// Four days, closed, and a disk that has no room for a move of `id`.
fn a_full_disk(disk: &TestDisk) -> Result<History, Box<dyn std::error::Error>> {
    let history = open(disk)?;
    let mut dice = Dice::new(4);
    for day in 0..4 {
        let from = START + day * DAY;
        history.record(&happenings(&mut dice, from, from + DAY));
        history.record(&[
            change("sensor.first", from + 1, "1"),
            change("sensor.second", from + 2, "2"),
        ]);
        history.tidy(from + DAY + HOUR, true)?;
    }
    disk.set_room(Some(disk.used() + 5_000));
    Ok(history)
}

#[test]
fn what_is_old_goes_while_a_move_waits_for_room() -> TestResult {
    let disk = TestDisk::default();
    let history = a_full_disk(&disk)?;
    disk.set_room(Some(disk.used() + 100));
    assert!(history.remove("sensor.first").is_err());
    let before = disk.used();
    // The first time there is only room afterwards.
    let _ = history.tidy(START + 20 * DAY, true);
    assert!(disk.used() < before, "{} {before}", disk.used());
    history.tidy(START + 20 * DAY + HOUR, true)?;
    assert!(!has(&disk, "sensor.first"));
    Ok(())
}

#[test]
fn what_happens_goes_to_files_while_a_move_waits() -> TestResult {
    let disk = TestDisk::default();
    let history = a_full_disk(&disk)?;
    disk.set_room(None);
    // The file of a day cannot be written anew.
    let broken = START.div_euclid(DAY) + 2;
    disk.refuse(Some(&format!("detail-{broken}-")));
    assert!(history.rename("sensor.first", "sensor.third").is_err());
    let at = START + 6 * DAY;
    history.record(&[change("sensor.first", at, "7")]);
    let many = (0..100).map(|n| change("sensor.bath", at + n, &n.to_string()));
    history.record(&many.collect::<Vec<_>>());
    history.save()?;
    assert!(history.tidy(at + HOUR, false).is_err());
    let has_day = |disk: &TestDisk| {
        let day = format!("detail-{}-", at.div_euclid(DAY));
        disk.names().iter().any(|name| name.starts_with(&day))
    };
    assert!(has_day(&disk));
    // The order is not forgotten, and is not about what came after it.
    disk.refuse(None);
    let after = open(&disk.after_power_cut(&mut Dice::new(1)))?;
    after.tidy(at + HOUR, false)?;
    history.tidy(at + HOUR, false)?;
    assert_eq!(told(&after, "sensor.first"), ["7"]);
    assert_eq!(told(&after, "sensor.third"), ["1", "1", "1", "1"]);
    assert_eq!(told(&history, "sensor.first"), ["7"]);
    assert_eq!(told(&history, "sensor.third"), ["1", "1", "1", "1"]);
    Ok(())
}

/// Four days with a move of `sensor.first` to `sensor.third` that waits: the
/// file of the second day cannot be written.
fn a_move_that_waits(disk: &TestDisk) -> Result<History, Box<dyn std::error::Error>> {
    let history = a_full_disk(disk)?;
    disk.set_room(None);
    // It is known by its unit in the files only.
    let first = Change {
        description: Some(Arc::new(Description {
            unit: Some("°C".into()),
            ..Description::default()
        })),
        ..change("sensor.first", START + 3 * DAY + 5, "1")
    };
    history.record(&[first]);
    history.tidy(START + 4 * DAY + HOUR, false)?;
    history.record(&[change("sensor.first", START + 4 * DAY + 2 * HOUR, "1")]);
    history.save()?;
    disk.refuse(Some(&format!("detail-{}-", START.div_euclid(DAY) + 1)));
    assert!(history.rename("sensor.first", "sensor.third").is_err());
    Ok(history)
}

#[test]
fn files_are_not_put_together_when_an_id_means_two_things_in_them() -> TestResult {
    let disk = TestDisk::default();
    let history = a_full_disk(&disk)?;
    disk.set_room(None);
    // Enough for a file of its own each time, before the day is over.
    let from = START + 4 * DAY + 2 * HOUR;
    let fill = |part: i64, state: &str| {
        let at = from + part * 1_000;
        history.record(&[change("sensor.first", at, state)]);
        let many = (0..70).map(|n| change("sensor.bath", at + n, &n.to_string()));
        history.record(&many.collect::<Vec<_>>());
        history.save()
    };
    fill(0, "1")?;
    history.tidy(from, false)?;
    disk.refuse(Some(&format!("detail-{}-", START.div_euclid(DAY) + 1)));
    assert!(history.rename("sensor.first", "sensor.third").is_err());
    for part in 1..12 {
        fill(part, "7")?;
        assert!(history.tidy(from + HOUR, false).is_err());
    }
    disk.refuse(None);
    history.tidy(from + HOUR, false)?;
    assert_eq!(told(&history, "sensor.first"), ["7"; 11]);
    assert_eq!(told(&history, "sensor.third"), ["1"; 5]);
    Ok(())
}

#[test]
fn a_move_that_waits_is_told_again_and_done_once() -> TestResult {
    for number in 1.. {
        let disk = TestDisk::default();
        let history = a_move_that_waits(&disk)?;
        // In the log in which the move is.
        let at = START + 5 * DAY;
        history.record(&[change("sensor.first", at, "7")]);
        history.save()?;
        disk.fail_at(number);
        assert!(history.tidy(at + DAY + HOUR, false).is_err());
        drop(history);
        let is_done = !disk.is_off();
        let disk = disk.after_power_cut(&mut Dice::new(number));
        let history = open(&disk)?;
        assert_eq!(told(&history, "sensor.first"), ["7"], "{number}");
        assert_eq!(told(&history, "sensor.third"), ["1"; 6], "{number}");
        let unit = |id: &str| history.known(id).map(|known| known.unit.clone());
        assert_eq!(unit("sensor.first"), Some(None), "{number}");
        assert_eq!(unit("sensor.third"), Some(Some("°C".into())), "{number}");
        if is_done {
            assert!(number > 5);
            break;
        }
    }
    Ok(())
}

#[test]
fn what_the_log_says_of_a_moved_one_has_its_description() -> TestResult {
    let disk = TestDisk::default();
    drop(a_move_that_waits(&disk)?);
    let disk = disk.after_power_cut(&mut Dice::new(1));
    disk.set_broken(Some("unfinished"));
    let history = open(&disk)?;
    let hot = history.view.read().hot.clone();
    let in_memory = hot.entities.get("sensor.third").ok_or("not there")?;
    let units: Vec<_> = in_memory
        .descriptions()
        .iter()
        .map(|d| d.1.unit.clone())
        .collect();
    assert_eq!(units, [Some("°C".into())]);
    Ok(())
}

#[test]
fn a_second_move_waits_behind_the_first() -> TestResult {
    let disk = TestDisk::default();
    let history = a_full_disk(&disk)?;
    disk.set_broken(Some("unfinished"));
    assert!(history.remove("sensor.first").is_err());
    assert!(history.remove("sensor.second").is_err());
    // Again, and it is not done yet.
    assert!(history.remove("sensor.second").is_err());
    disk.set_broken(None);
    disk.set_room(None);
    history.tidy(START + 4 * DAY + HOUR, true)?;
    assert!(!has(&disk, "sensor.first") && !has(&disk, "sensor.second"));
    Ok(())
}

#[test]
fn moves_that_wait_are_done_one_after_the_other() -> TestResult {
    for restarts in [false, true] {
        let disk = TestDisk::default();
        let mut history = a_full_disk(&disk)?;
        // There is a log to write to.
        disk.set_room(None);
        history.record(&[change("light.hall", START + 4 * DAY + 1, "on")]);
        history.save()?;
        disk.set_broken(Some("unfinished"));
        for (from, to) in [
            ("sensor.first", "sensor.third"),
            ("sensor.second", "sensor.first"),
            ("sensor.third", "sensor.fourth"),
        ] {
            assert!(history.rename(from, to).is_err());
            // It has its name and unit at once.
            assert!(history.known(to).is_some());
        }
        disk.set_broken(None);
        if restarts {
            drop(history);
            history = open(&disk.after_power_cut(&mut Dice::new(1)))?;
        } else {
            history.tidy(START + 4 * DAY + HOUR, true)?;
        }
        assert_eq!(told(&history, "sensor.first"), ["2"; 4], "{restarts}");
        assert_eq!(told(&history, "sensor.fourth"), ["1"; 4], "{restarts}");
        for id in ["sensor.second", "sensor.third"] {
            assert!(told(&history, id).is_empty(), "{restarts} {id}");
        }
    }
    Ok(())
}

/// How far the home was there is known by the last file, whichever is written
/// anew when no log is left: a command does that, one after the other.
#[test]
fn a_move_does_not_change_until_when_the_home_was_there() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    let day = |day: i64| START + day * DAY;
    history.record(&[
        change("light.old_1", day(0), "on"),
        change("light.old_2", day(0) + 1, "on"),
        change("light.old_1", day(1), ""),
        change("light.old_2", day(1) + 1, ""),
    ]);
    for number in 0..30 {
        let warm = (200 + number % 5).to_string();
        history.record(&[
            change("sensor.bath", day(number), &warm),
            change("binary_sensor.door", day(number) + HOUR, "on"),
        ]);
        history.save()?;
        history.know_until(day(number + 1));
        history.tidy(day(number + 1) + HOUR, true)?;
    }
    let end = day(30) + 2 * HOUR;
    history.break_off(end);
    history.save()?;
    drop(history);
    for id in ["light.old_1", "light.old_2"] {
        let history = open(&disk)?;
        assert_eq!(history.known_until(), end, "{id}");
        history.remove(id)?;
    }
    let history = open(&disk)?;
    assert_eq!(history.known_until(), end);
    history.tidy(end, true)?;
    drop(history);
    // Also when a file of averages has to be repaired that is from before.
    let name = disk.names().into_iter().rfind(|n| n.starts_with("hours-"));
    let name = name.ok_or("no averages")?;
    let mut content = disk.content(&name).ok_or("no content")?;
    content[9] ^= 0xFF;
    disk.put(&name, &content);
    let history = open(&disk)?;
    for id in ["binary_sensor.door", "sensor.bath"] {
        let _ = told(&history, id);
        let _ = super::more::days(&history, id, end);
    }
    history.tidy(end, true)?;
    assert!(disk.names().iter().any(|name| name.starts_with("damaged-")));
    drop(history);
    assert_eq!(open(&disk)?.known_until(), end);
    Ok(())
}

/// What every entity has said, with nothing but its ids changed.
#[derive(Default)]
struct Names(BTreeMap<String, BTreeMap<i64, String>>);

impl Names {
    fn say(&mut self, id: &str, at: i64, state: &str) {
        let states = self.0.entry(id.to_owned()).or_default();
        states.insert(at, state.to_owned());
    }

    fn change(&mut self, from: &str, to: Option<&str>) {
        let states = self.0.remove(from);
        if let (Some(states), Some(to)) = (states, to) {
            self.0.entry(to.to_owned()).or_default().extend(states);
        }
    }

    fn compare(&self, history: &History, case: &str) {
        for id in LETTERS {
            let expected = self.0.get(id).cloned().unwrap_or_default();
            let expected: Vec<String> = expected.into_values().collect();
            assert_eq!(told(history, id), expected, "{case}, {id}");
        }
    }
}

const LETTERS: [&str; 4] = ["light.a", "light.b", "light.c", "light.p"];

/// Homes in which moves wait for a file that cannot be written or read, and
/// that start again meanwhile.
#[test]
fn moves_wait_in_their_order_over_many_starts() -> TestResult {
    for seed in 0..400 {
        let mut dice = Dice::new(5_000 + seed);
        let mut disk = TestDisk::default();
        let mut history = open(&disk)?;
        let mut names = Names::default();
        let mut at = START;
        for step in 0..40 {
            let id = LETTERS[dice.index(LETTERS.len())];
            match dice.below(9) {
                0..=2 => {
                    at += 1 + dice.below(DAY / 3);
                    let state = format!("s{step}");
                    history.record(&[change(id, at, &state)]);
                    history.save()?;
                    names.say(id, at, &state);
                }
                3 | 4 => {
                    let to = LETTERS[dice.index(LETTERS.len())];
                    if to != id {
                        let _ = history.rename(id, to);
                        names.change(id, Some(to));
                    }
                }
                5 => {
                    let _ = history.remove(id);
                    names.change(id, None);
                }
                6 => {
                    let _ = history.tidy(at + HOUR, false);
                }
                7 => {
                    // Some file cannot be written from now on, or all can.
                    let day = at.div_euclid(DAY) - dice.below(4);
                    let day = format!("detail-{day}-");
                    // Tries that fail use up numbers.
                    let which = if dice.once_in(3) { "detail-" } else { &*day };
                    disk.refuse((!dice.once_in(3)).then_some(which));
                }
                _ => {
                    drop(history);
                    disk = disk.after_power_cut(&mut dice);
                    let day = at.div_euclid(DAY) - dice.below(4);
                    disk.refuse(Some(&format!("detail-{day}-")));
                    if dice.once_in(2) {
                        disk.set_broken(Some(&format!("detail-{day}-")));
                    }
                    history = open(&disk)?;
                    disk.set_broken(None);
                }
            }
        }
        disk.refuse(None);
        drop(history);
        let history = open(&disk)?;
        history.tidy(at + 2 * DAY, false)?;
        names.compare(&history, &format!("home {seed}"));
    }
    Ok(())
}

#[test]
fn what_is_said_after_a_start_is_not_from_before_a_move() -> TestResult {
    let disk = TestDisk::default();
    let history = a_full_disk(&disk)?;
    disk.set_room(None);
    history.record(&[change("light.hall", START + 4 * DAY, "on")]);
    history.save()?;
    disk.refuse(Some("-1-"));
    // Each try to close the day uses up a number.
    for _ in 0..90 {
        assert!(history.tidy(START + 5 * DAY + HOUR, false).is_err());
    }
    assert!(history.remove("sensor.first").is_err());
    drop(history);
    // One file still waits, and the others can be written.
    disk.refuse(Some(&format!("detail-{}-", START.div_euclid(DAY) + 1)));
    let history = open(&disk)?;
    history.record(&[change("sensor.first", START + 5 * DAY, "7")]);
    history.save()?;
    assert!(history.tidy(START + 6 * DAY + HOUR, false).is_err());
    disk.refuse(None);
    history.tidy(START + 6 * DAY + HOUR, false)?;
    assert_eq!(told(&history, "sensor.first"), ["7"]);
    Ok(())
}

#[test]
fn a_move_is_told_twice_if_the_other_way_was_in_between() -> TestResult {
    let disk = TestDisk::default();
    let history = a_full_disk(&disk)?;
    disk.set_room(None);
    // One that is only in files that cannot be read at the next start.
    let (guest, other) = ("light.guest", "light.other");
    let at = START + DAY + HOUR;
    history.record(&[change(guest, at, "on"), change(guest, at + HOUR, "")]);
    history.tidy(START + 4 * DAY + HOUR, false)?;
    drop(history);
    let unread = format!("-{}-", START.div_euclid(DAY) + 1);
    disk.set_broken(Some(&unread));
    let history = open(&disk)?;
    for (from, to) in [(guest, other), (other, guest), (guest, other)] {
        assert!(history.rename(from, to).is_err());
    }
    drop(history);
    disk.set_broken(None);
    let history = open(&disk)?;
    history.tidy(START + 5 * DAY, false)?;
    assert_eq!(told(&history, other), ["on", ""]);
    assert_eq!(told(&history, guest), [""; 0]);
    Ok(())
}

#[test]
fn a_move_is_about_what_came_after_the_same_one_too() -> TestResult {
    let disk = TestDisk::default();
    let history = a_full_disk(&disk)?;
    disk.set_room(None);
    let (guest, other) = ("light.guest", "light.other");
    let visit = |day: i64, state| {
        let at = START + day * DAY + HOUR;
        [change(guest, at, state), change(guest, at + HOUR, "")]
    };
    let unread = |day: i64| format!("-{}-", START.div_euclid(DAY) + day);
    history.record(&visit(1, "first"));
    history.tidy(START + 4 * DAY + HOUR, false)?;
    drop(history);
    // The first visit cannot be read, and is to go to the other.
    disk.set_broken(Some(&unread(1)));
    let history = open(&disk)?;
    assert!(history.rename(guest, other).is_err());
    history.record(&visit(5, "second"));
    history.save()?;
    history.tidy(START + 6 * DAY + HOUR, false)?;
    drop(history);
    // At the next start nothing can be read.
    disk.set_broken(Some("-1-"));
    let history = open(&disk)?;
    assert!(history.rename(guest, other).is_err());
    drop(history);
    disk.set_broken(None);
    let history = open(&disk)?;
    history.tidy(START + 6 * DAY + HOUR, false)?;
    assert_eq!(told(&history, other), ["first", "", "second", ""]);
    assert_eq!(told(&history, guest), [""; 0]);
    Ok(())
}

#[test]
fn all_that_came_after_a_move_is_told_again_with_it() -> TestResult {
    let disk = TestDisk::default();
    let history = a_full_disk(&disk)?;
    disk.set_room(None);
    // It was there on one day, of which nothing can be written anew.
    let (guest, other, third) = ("light.guest", "light.other", "light.third");
    let at = START + DAY + HOUR;
    history.record(&[change(guest, at, "on"), change(guest, at + HOUR, "")]);
    history.tidy(START + 4 * DAY + HOUR, false)?;
    disk.refuse(Some(&format!("-{}-", START.div_euclid(DAY) + 1)));
    assert!(history.rename(guest, other).is_err());
    let at = START + 5 * DAY;
    history.record(&[change(guest, at, "off")]);
    assert!(history.rename(guest, third).is_err());
    // The earlier one gets its first id back.
    assert!(history.rename(other, guest).is_err());
    history.save()?;
    assert!(history.tidy(at + DAY + HOUR, false).is_err());
    drop(history);
    disk.refuse(None);
    let history = open(&disk)?;
    history.tidy(at + DAY + HOUR, false)?;
    assert_eq!(told(&history, guest), ["on", ""]);
    assert_eq!(told(&history, third), ["off"]);
    assert_eq!(told(&history, other), [""; 0]);
    Ok(())
}

// ---- two states of one moment ---------------------------------------------

#[test]
fn the_new_one_is_known_when_the_old_one_goes_in_the_same_moment() -> TestResult {
    let (a, b) = ("binary_sensor.a", "binary_sensor.b");
    // The old one, the new one, and the id that they have together.
    for (old, new, id) in [(a, b, a), (a, b, b), (b, a, a), (b, a, b)] {
        for in_files in [false, true] {
            // If both say something, it is the one that had the id already.
            for (last, expected) in [("", "on"), ("open", if id == new { "on" } else { "open" })] {
                let history = open(&TestDisk::default())?;
                let at = START + 5 * HOUR;
                history.record(&[
                    change(old, START, "off"),
                    change(old, at, last),
                    change(new, at, "on"),
                ]);
                if in_files {
                    history.tidy(START + 2 * DAY + HOUR, true)?;
                }
                history.rename(if id == new { old } else { new }, id)?;
                history.know_until(START + 3 * DAY);
                for hours in [6, 30, 60] {
                    let found = history.state_at(id, START + hours * HOUR);
                    let found = found.map(|s| s.value.to_string());
                    let case = format!("{old} to {new} as {id}, {in_files}, {last}, {hours}");
                    assert_eq!(found.as_deref(), Some(expected), "{case}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn what_comes_late_for_the_moment_from_which_nothing_was_known_counts() -> TestResult {
    let id = "binary_sensor.door";
    let history = open(&TestDisk::default())?;
    let at = START + 5 * HOUR;
    history.record(&[change(id, START, "off"), change(id, at, "")]);
    let now = START + DAY + HOUR;
    history.tidy(now, true)?;
    history.record(&[change(id, at, "on")]);
    history.know_until(now);
    for _ in 0..2 {
        for time in [at, at + HOUR, now - 1] {
            let found = history.state_at(id, time).map(|s| s.value.to_string());
            assert_eq!(found.as_deref(), Some("on"), "{}", time - at);
        }
        history.tidy(now, true)?;
    }
    Ok(())
}

#[test]
fn a_meter_that_goes_on_under_another_id_goes_on_from_its_number() -> TestResult {
    let history = open(&TestDisk::default())?;
    let meter = |id, at, state| of_class("total_increasing", change(id, at, state));
    let at = START + 5 * HOUR;
    history.record(&[
        meter("sensor.old", START, "100"),
        meter("sensor.old", at, ""),
        meter("sensor.new", at, "unavailable"),
        meter("sensor.new", START + DAY + HOUR, "103"),
    ]);
    history.tidy(START + 2 * DAY + HOUR, true)?;
    history.rename("sensor.old", "sensor.new")?;
    history.know_until(START + 2 * DAY);
    history.tidy(START + 2 * DAY + 2 * HOUR, true)?;
    let found = growth(&history, "sensor.new", START + 2 * DAY);
    assert!(is(found.iter().sum(), 3.0), "{found:?}");
    Ok(())
}

// ---- a file that the disk does not read -----------------------------------

#[test]
fn a_history_is_not_taken_out_before_every_file_was_read() -> TestResult {
    let disk = TestDisk::default();
    let history = a_full_disk(&disk)?;
    disk.set_room(None);
    let second = START + 6 * DAY;
    history.record(&[change("light.guest", START + DAY + HOUR, "on")]);
    history.record(&[change("light.guest", START + DAY + 2 * HOUR, "")]);
    history.tidy(START + 4 * DAY + HOUR, false)?;
    drop(history);
    // The disk does not read the files of the second day at the start.
    let unread = format!("-{}-", START.div_euclid(DAY) + 1);
    disk.set_broken(Some(&unread));
    let history = open(&disk)?;
    assert!(history.remove("sensor.first").is_err());
    // It is in that file only.
    assert!(history.remove("light.guest").is_err());
    // What comes later is a new one, and the files are kept in order.
    history.record(&[change("sensor.first", second, "7")]);
    history.save()?;
    history.tidy(second + DAY + HOUR, false)?;
    let logs = |disk: &TestDisk| {
        let names = disk.names().into_iter();
        names.filter(|name| name.starts_with("log-")).count()
    };
    assert_eq!(logs(&disk), 1);
    let writes = disk.counts();
    history.tidy(second + DAY + HOUR, false)?;
    assert_eq!(disk.counts(), writes);
    assert_eq!(told(&history, "sensor.first"), ["7"]);
    drop(history);
    // Still not.
    let history = open(&disk)?;
    assert_eq!(told(&history, "sensor.first"), ["7"]);
    drop(history);
    disk.set_broken(None);
    let history = open(&disk)?;
    history.tidy(second + DAY + HOUR, false)?;
    assert_eq!(told(&history, "sensor.first"), ["7"]);
    assert!(!has(&disk, "light.guest"));
    history.remove("sensor.first")?;
    assert!(!has(&disk, "sensor.first"));
    Ok(())
}

#[test]
fn a_damaged_log_goes_with_a_history_that_is_taken_out() -> TestResult {
    let disk = TestDisk::default();
    let history = open(&disk)?;
    for n in 0..3 {
        history.record(&[change("sensor.first", START + n, &n.to_string())]);
        history.save()?;
    }
    drop(history);
    let names = disk.names();
    let [log] = &names[..] else {
        return Err("not one log".into());
    };
    let mut content = disk.content(log).ok_or("no content")?;
    // The second record: after the header, and the first one with the id.
    let marks = content.windows(2).enumerate();
    let mut marks = marks.filter(|(_, two)| *two == [0xCA, 0x5E]);
    let second = marks.nth(1).ok_or("no second record")?.0;
    content[second + 6] ^= 0xFF;
    disk.put(log, &content);
    let history = open(&disk)?;
    history.remove("sensor.first")?;
    assert!(!has(&disk, "sensor.first"));
    Ok(())
}

// ---- meters that begin again ----------------------------------------------

#[test]
fn a_meter_that_begins_again_very_often_is_no_more_work() {
    let count = 60_000;
    let states: Vec<Entry> = (0..count)
        .map(|n| Entry {
            at: n * 1_000,
            value: Value::Number(Number::decimal(5, 0)),
        })
        .collect();
    let rule = Rule {
        resets: (0..count).map(|n| n * 1_000).collect(),
        ..Rule::from(Meter::Total)
    };
    let begun = Instant::now();
    let windows = windows_of(None, &states, (0, DAY), DAY, &rule);
    assert!(is(windows[0].growth.value(), 5.0 * 59_999.0));
    assert!(begun.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_device_that_is_often_away_is_no_more_work() -> TestResult {
    let history = home(&TestDisk::default(), "UTC")?;
    let (away, reset) = ("sensor.energy", "sensor.energy#last_reset");
    let noon = START + DAY / 2;
    history.record(&[
        of_class("total", change(away, START, "100")),
        change(reset, START, "monday"),
        change("light.hall", START, "off"),
        change(away, noon - 2, "105"),
        change(reset, noon - 1, "tuesday"),
    ]);
    // It goes on over midnight, until it says a number again.
    let states = (0..16_000).map(|n: i64| {
        let state = if n % 2 == 0 { "unavailable" } else { "unknown" };
        [away, "light.hall"].map(|id| change(id, noon + n * 4_000, state))
    });
    for some in states.flatten().collect::<Vec<_>>().chunks(4_000) {
        history.record(some);
    }
    let end = noon + 16_000 * 4_000;
    history.record(&[change(away, end, "3"), change("light.hall", end, "on")]);
    history.know_until(START + 2 * DAY);
    for _ in 0..2 {
        let begun = Instant::now();
        let found = growth(&history, away, START + 2 * DAY);
        assert!(is(found.iter().sum(), 8.0), "{found:?}");
        let events = history.events(&["light.hall"], end - HOUR, START + 2 * DAY, 9);
        assert_eq!(events.len(), 1);
        for id in [away, "light.hall"] {
            assert!(history.page(id, Span::Day, START + 2 * DAY).is_some());
        }
        history.tidy(START + 2 * DAY + HOUR, true)?;
        assert!(
            begun.elapsed() < Duration::from_secs(5),
            "{:?}",
            begun.elapsed()
        );
    }
    Ok(())
}

#[test]
fn only_a_total_says_when_it_began_again() -> TestResult {
    for (class, expected) in [
        ("total", 12_347.0),
        ("total_increasing", 2.0),
        ("measurement", 0.0),
    ] {
        let history = home(&TestDisk::default(), "UTC")?;
        history.record(&[
            of_class(class, change(METER, START, "12345")),
            change("sensor.energy#last_reset", START, "monday"),
            change("sensor.energy#last_reset", START + HOUR, "tuesday"),
            change(METER, START + HOUR, "12347"),
        ]);
        history.know_until(START + DAY);
        for tidied in [false, true] {
            let found = growth(&history, METER, START + DAY);
            assert!(is(found[0], expected), "{class} {tidied}: {found:?}");
            history.tidy(START + DAY + HOUR, true)?;
        }
    }
    Ok(())
}

#[test]
fn a_beginning_before_midnight_counts_for_the_first_number_after_it() -> TestResult {
    let reset = "sensor.energy#last_reset";
    // Nothing between them, or that the meter could not be reached.
    for between in [None, Some(23)] {
        let history = home(&TestDisk::default(), "UTC")?;
        let at = |hour: i64| START + hour * HOUR;
        history.record(&[
            of_class("total", change(METER, at(1), "100")),
            change(reset, at(1), "monday"),
            change(METER, at(2), "105"),
            change(reset, at(22), "tuesday"),
        ]);
        if let Some(hour) = between {
            history.record(&[change(METER, at(hour), "unavailable")]);
        }
        history.record(&[change(METER, at(25), "1")]);
        history.know_until(at(48));
        for tidied in [false, true] {
            let found = growth(&history, METER, at(48));
            let is_right = is(found[0], 5.0) && is(found[1], 1.0);
            assert!(is_right, "{between:?} {tidied}: {found:?}");
            history.tidy(at(49), true)?;
        }
    }
    Ok(())
}

#[test]
fn a_beginning_counts_once_also_when_only_averages_are_left() -> TestResult {
    let reset = "sensor.energy#last_reset";
    let history = home(&TestDisk::default(), "UTC")?;
    let at = |hour: i64| START + hour * HOUR;
    history.record(&[
        of_class("total", change(METER, at(1), "100")),
        change(reset, at(1), "monday"),
        change(METER, at(2), "105"),
        change(reset, at(3), "tuesday"),
        change(METER, at(3), "7"),
        change(METER, at(4), "unavailable"),
    ]);
    let day = START + 20 * DAY;
    history.tidy(day, true)?;
    history.record(&[change(METER, day + HOUR, "9")]);
    history.know_until(day + 2 * HOUR);
    let days = days(&history, METER, day + 2 * HOUR);
    let last = days.last().ok_or("no day")?;
    assert!(last.start == day && is(last.growth, 2.0), "{last:?}");
    Ok(())
}

// ---- pages ----------------------------------------------------------------

#[test]
fn no_stretch_ends_before_it_begins() -> TestResult {
    let history = home(&TestDisk::default(), "UTC")?;
    history.record(&[change("light.hall", START, "on")]);
    history.know_until(START + HOUR);
    for later in [HOUR, 10 * HOUR, 3 * DAY, 30 * DAY] {
        for span in [Span::Hours, Span::Day, Span::Week] {
            let page = history.page("light.hall", span, START + later);
            let page = page.ok_or("no page")?;
            let stretches = &page.series[0].stretches;
            assert!(stretches.iter().all(|s| s.from < s.to), "{stretches:?}");
        }
    }
    let page = history.page("light.hall", Span::Day, START + 10 * HOUR);
    let page = page.ok_or("no page")?;
    let found: Vec<_> = page.series[0].stretches.iter().collect();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].from, found[0].to), (START, START + HOUR));
    Ok(())
}

// ---- days that agree ------------------------------------------------------

#[test]
fn a_day_begins_with_what_the_day_before_has_gained() -> TestResult {
    let make = |disk: &TestDisk| -> Result<(History, i64), Box<dyn std::error::Error>> {
        let history = open(disk)?;
        for day in 0..3 {
            let at = START + day * DAY + HOUR;
            history.record(&[change("sensor.bath", at, &day.to_string())]);
        }
        let now = START + 3 * DAY + HOUR;
        history.tidy(now, true)?;
        // One that was not there comes late, and another number.
        history.record(&[
            change("light.late", START + 5 * HOUR, "on"),
            change("sensor.bath", START + 6 * HOUR, "9"),
        ]);
        history.save()?;
        Ok((history, now))
    };
    for number in 1.. {
        let disk = TestDisk::default();
        let (history, now) = make(&disk)?;
        disk.fail_at(number);
        let tidied = history.tidy(now, true);
        drop(history);
        let is_done = tidied.is_ok() && !disk.is_off();
        let disk = disk.after_power_cut(&mut Dice::new(number));
        let history = open(&disk)?;
        history.tidy(now, true)?;
        history.know_until(now);
        for day in 1..3 {
            let at = START + day * DAY;
            let found = history.state_at("light.late", at).map(|s| s.since);
            assert_eq!(found, Some(START + 5 * HOUR), "{number} {day}");
        }
        let first = days(&history, "sensor.bath", now);
        assert!(
            is(first[1].mean, (9.0 + 23.0) / 24.0),
            "{number}: {first:?}"
        );
        // Nothing is left to do.
        let writes = disk.counts();
        history.tidy(now, true)?;
        assert_eq!(disk.counts(), writes, "{number}");
        if is_done {
            assert!(number > 20);
            break;
        }
    }
    Ok(())
}

/// Homes in which things come late, histories move and the power fails,
/// compared with a list of all states.
#[test]
fn moves_late_states_and_power_cuts_together_leave_every_day_right() -> TestResult {
    for seed in 0..40 {
        let mut dice = Dice::new(1_000 + seed);
        let mut disk = TestDisk::default();
        let mut history = open(&disk)?;
        let mut model = Model::default();
        for day in 0..14 {
            let from = START + day * DAY;
            let now = from + DAY + HOUR;
            let mut changes = happenings(&mut dice, from, from + DAY);
            changes.push(change("light.other", from + 1, "on"));
            // Something of the days before, of which there are details.
            if day > 1 && dice.once_in(2) {
                let late = happenings(&mut dice, from - DAY, from);
                changes.extend(late.into_iter().take(3));
            }
            for change in &changes {
                model.add(change);
            }
            history.record(&changes);
            history.save()?;
            for _ in 0..3 {
                match dice.below(6) {
                    0 | 1 => disk.fail_at(1 + dice.below(60).unsigned_abs()),
                    2 => disk.set_broken(Some("unfinished")),
                    3 => disk.set_room(Some(disk.used() + dice.below(20_000).unsigned_abs())),
                    _ => {}
                }
                let id = IDS[dice.index(IDS.len())];
                let away = format!("{id}_away");
                let done = match dice.below(4) {
                    0 => history.remove("light.other"),
                    1 => history
                        .rename(id, &away)
                        .and_then(|()| history.rename(&away, id)),
                    2 => {
                        // One waits behind the other.
                        let one = history.rename(id, &away);
                        let other = history.rename(&away, id);
                        one.and(other)
                    }
                    _ => history.tidy(now, true),
                };
                disk.set_broken(None);
                disk.set_room(None);
                if disk.is_off() || (done.is_err() && dice.once_in(2)) {
                    drop(history);
                    disk = disk.after_power_cut(&mut dice);
                    history = open(&disk)?;
                }
                disk.fail_at(1 << 40);
                if done.is_err() {
                    // It may have stopped half way.
                    history.rename(&away, id)?;
                }
            }
            history.tidy(now, true)?;
            compare(&history, &model, now)
                .map_err(|error| format!("home {seed}, day {day}: {error}"))?;
            history.remove("light.other")?;
            assert!(!has(&disk, "light.other"), "home {seed}, day {day}");
        }
    }
    Ok(())
}

// ---- events, and days of which nothing is known -----------------------------

/// Each press of a button says which one it was, however many there are.
#[test]
fn a_button_that_is_pressed_all_day_is_no_more_work() -> TestResult {
    let disk = TestDisk::default();
    let history = home(&disk, "UTC")?;
    let (button, kind) = ("event.button", "event.button#event_type");
    let count = 16_000;
    let presses = (0..count).map(|n: i64| {
        let at = START + n * 5_000;
        let which = if n % 2 == 0 { "single" } else { "double" };
        [
            change(button, at, &format!("press {n}")),
            change(kind, at, which),
        ]
    });
    for some in presses.flatten().collect::<Vec<_>>().chunks(4_000) {
        history.record(some);
    }
    history.know_until(START + 2 * DAY);
    for _ in 0..2 {
        let begun = Instant::now();
        let events = history.events(&[button], START, START + DAY, usize::MAX);
        assert!(
            begun.elapsed() < Duration::from_secs(5),
            "{:?}",
            begun.elapsed()
        );
        assert_eq!(events.len(), 16_000);
        for (number, event) in events.iter().enumerate() {
            let which = if number % 2 == 0 { "single" } else { "double" };
            assert_eq!(event.kind.as_deref(), Some(which), "{number}");
        }
        // The first one of a time that begins in between.
        let from = START + 5_000 + 1;
        let events = history.events(&[button], from, START + DAY, 1);
        assert_eq!(events[0].kind.as_deref(), Some("single"));
        history.tidy(START + 2 * DAY + HOUR, true)?;
    }
    Ok(())
}

/// The hub was off for days, and the door was opened meanwhile. That is told
/// wherever the question begins.
#[test]
fn a_change_after_days_of_which_nothing_is_known_is_told() -> TestResult {
    let disk = TestDisk::default();
    let history = home(&disk, "UTC")?;
    let (door, lamp) = ("binary_sensor.door", "light.hall");
    let back = START + 3 * DAY + HOUR;
    history.record(&[
        change(door, START + HOUR, "off"),
        change(lamp, START + HOUR, "off"),
        change(door, START + 2 * HOUR, ""),
        // Something else is known on the days in between.
        change(lamp, START + DAY + HOUR, "on"),
        change(lamp, START + 2 * DAY + HOUR, "off"),
        change(door, back, "on"),
    ]);
    history.know_until(START + 4 * DAY);
    for _ in 0..2 {
        for hours in 2..73 {
            let events = history.events(&[door], START + hours * HOUR, START + 4 * DAY, 9);
            let at: Vec<_> = events.iter().map(|event| event.at).collect();
            assert_eq!(at, [back], "{hours}");
        }
        history.tidy(START + 4 * DAY + HOUR, true)?;
    }
    Ok(())
}
