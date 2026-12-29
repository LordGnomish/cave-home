// SPDX-License-Identifier: Apache-2.0
//! How many codes a lock takes that does not say whether one was wrong.

use crate::drawn::Drawn;
use cave_home_tries::{CodesInARow, LockRule};
use std::time::Duration;

/// The numbers of the page.
const PAGE: LockRule = LockRule {
    in_a_row: 5,
    pause: Duration::from_secs(60),
    count_for: Duration::from_secs(15 * 60),
};

/// A lock, and somebody who looks on and writes down what happens.
#[derive(Clone)]
struct Watched {
    codes: CodesInARow,
    rule: LockRule,
    now: Duration,
    /// When it has taken a code since it has moved.
    taken: Vec<Duration>,
}

impl Watched {
    const fn new(rule: LockRule) -> Self {
        Self {
            codes: CodesInARow::new(Duration::ZERO),
            rule,
            now: Duration::ZERO,
            taken: Vec::new(),
        }
    }

    /// How many of those that it has taken still count.
    fn in_a_row(&self) -> usize {
        let mut in_a_row = 0;
        let mut next = self.now;
        for &taken in self.taken.iter().rev() {
            if next.saturating_sub(taken) >= self.rule.count_for {
                break;
            }
            in_a_row += 1;
            next = taken;
        }
        in_a_row
    }

    /// Somebody sends a code, a while `after` the last one. Return whether the
    /// lock takes it.
    fn is_sent(&mut self, after: Duration, has_moved: bool) -> bool {
        self.now += after;
        if has_moved {
            self.taken.clear();
        }
        let before = self.codes.clone();
        let takes_one = self.codes.takes_one(self.now, has_moved, &self.rule);

        let first = self.rule.in_a_row as usize;
        let is_one_of_the_first = self.in_a_row() < first;
        let has_waited = |last| self.now.saturating_sub(last) >= self.rule.pause;
        let is_after_a_pause = self.taken.last().copied().is_some_and(has_waited);
        assert_eq!(takes_one, is_one_of_the_first || is_after_a_pause);
        if takes_one {
            self.taken.push(self.now);
        } else {
            // Whoever goes on sending them changes nothing.
            assert_eq!(self.codes, before);
        }
        let enough = self.in_a_row() >= first;
        assert_eq!(self.codes.has_had_enough(&self.rule), enough);
        takes_one
    }

    /// While a lock does not move it takes so many codes, and after them no more
    /// than one in each pause: whenever one begins to count, and for how long.
    fn has_not_taken_too_many(&self) {
        let first = u128::from(self.rule.in_a_row);
        for (index, begin) in self.taken.iter().enumerate() {
            for (count, end) in (1_u128..).zip(&self.taken[index..]) {
                let pauses = end.saturating_sub(*begin).as_nanos() / self.rule.pause.as_nanos();
                assert!(count <= first + pauses, "{count} from {begin:?} to {end:?}");
            }
        }
    }
}

/// Everything that can happen with so many codes: each comes at once, in the
/// middle of the pause, after the pause, or when those before are forgotten.
fn whatever_happens(rule: LockRule, codes: usize, moves: &[bool]) -> usize {
    let half = rule.pause / 2;
    let mut courses = 0;
    let mut open = vec![(Watched::new(rule), 0)];
    while let Some((before, sent)) = open.pop() {
        courses += 1;
        if sent == codes {
            before.has_not_taken_too_many();
            continue;
        }
        for after in [Duration::ZERO, half, rule.pause, rule.count_for] {
            for &has_moved in moves {
                let mut course = before.clone();
                course.is_sent(after, has_moved);
                open.push((course, sent + 1));
            }
        }
    }
    courses
}

#[test]
fn while_a_lock_does_not_move_it_takes_so_many_codes_and_then_one_in_each_pause() {
    let mut courses = 0;
    for in_a_row in 1..=3 {
        let rule = LockRule {
            in_a_row,
            pause: Duration::from_nanos(2),
            count_for: Duration::from_nanos(6),
        };
        courses += whatever_happens(rule, 5, &[false, true]);
        // A lock that never moves, and more codes.
        courses += whatever_happens(rule, 8, &[false]);
    }
    assert_eq!(
        courses,
        3 * (8_usize.pow(6) - 1) / 7 + 3 * (4_usize.pow(9) - 1) / 3
    );
}

/// With the numbers of the page, for whoever sends codes all day: at once, now
/// and then, or once in a while.
#[test]
fn nobody_gets_further_than_five_codes_and_one_a_minute() {
    let mut drawn = Drawn::new(5);
    let mut taken = 0;
    for _ in 0..60 {
        let mut lock = Watched::new(PAGE);
        for _ in 0..500 {
            let longest = match drawn.below(16) {
                0 => 1_800_000_000_000,
                1..=6 => 90_000_000_000,
                _ => 5_000_000_000,
            };
            let after = Duration::from_nanos(drawn.below(longest));
            taken += usize::from(lock.is_sent(after, false));
        }
        lock.has_not_taken_too_many();
    }
    assert!(taken > 5_000, "it took {taken}");
}

/// Whoever sends a hundred at once, and then one in each second of an hour.
#[test]
fn in_an_hour_a_lock_that_does_not_move_takes_65_codes() {
    let mut lock = Watched::new(PAGE);
    let mut taken = 0;
    for _ in 0..100 {
        taken += usize::from(lock.is_sent(Duration::ZERO, false));
    }
    assert_eq!(taken, 5);
    for _ in 0..3_600 {
        taken += usize::from(lock.is_sent(Duration::from_secs(1), false));
    }
    assert_eq!(taken, 65);
}

/// Also if no codes in a row are allowed, and the lock has just moved.
#[test]
fn a_code_that_is_not_taken_changes_nothing() {
    let rule = LockRule {
        in_a_row: 0,
        ..PAGE
    };
    let mut codes = CodesInARow::new(Duration::ZERO);
    assert!(codes.takes_one(rule.pause, false, &rule));
    let before = codes.clone();
    assert!(!codes.takes_one(rule.pause, true, &rule));
    assert_eq!(codes, before);
}

/// Whoever has opened the door knew the code.
#[test]
fn a_lock_that_has_moved_takes_five_again() {
    let mut lock = Watched::new(PAGE);
    for has_moved in [false, true, true] {
        assert!(lock.is_sent(Duration::ZERO, has_moved));
        for _ in 0..4 {
            assert!(!lock.codes.has_had_enough(&PAGE));
            assert!(lock.is_sent(Duration::ZERO, false));
        }
        assert!(lock.codes.has_had_enough(&PAGE));
        assert!(!lock.is_sent(Duration::ZERO, false));
    }
}

/// Two send one at almost the same time, and the later one is heard first. And
/// times at the end of what can be counted.
#[test]
fn no_time_that_somebody_says_lets_one_more_in() {
    let now = Duration::from_secs(1_000);
    let mut codes = CodesInARow::new(now);
    for _ in 0..5 {
        assert!(codes.takes_one(now, false, &PAGE));
    }
    for earlier in [999, 940, 0] {
        assert!(!codes.takes_one(Duration::from_secs(earlier), false, &PAGE));
    }
    assert!(codes.takes_one(Duration::MAX, false, &PAGE));
    let for_ever = LockRule {
        in_a_row: 1,
        pause: Duration::MAX,
        count_for: Duration::MAX,
    };
    let mut codes = CodesInARow::new(now);
    assert!(codes.takes_one(now, false, &for_ever));
    assert!(!codes.takes_one(Duration::MAX, false, &for_ever));
}
