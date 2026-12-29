// SPDX-License-Identifier: Apache-2.0
//! A keypad that takes no code for a while after too many wrong ones.

use crate::TestResult;
use crate::drawn::Drawn;
use cave_home_tries::{Checked, CodeCredential, CodeError, Keypad, LockCode};
use std::time::Duration;

const RIGHT: Option<&str> = Some("4711");

/// What somebody does at a keypad.
#[derive(Debug, Clone, Copy)]
enum Typed {
    Nothing,
    NoCode,
    Wrong,
    Right,
}

impl Typed {
    const fn text(self) -> Option<&'static str> {
        match self {
            Self::Nothing => None,
            Self::NoCode => Some("47-11"),
            Self::Wrong => Some("0815"),
            Self::Right => RIGHT,
        }
    }
}

/// A keypad, and somebody who looks on and writes down what happens.
#[derive(Clone)]
struct Watched {
    keypad: Keypad,
    /// The same one, if nobody ever typed what is no code.
    without: Keypad,
    /// So many wrong codes in a row are too many.
    most: usize,
    pause: Duration,
    now: Duration,
    /// When the wrong codes were compared since the last right one.
    compared: Vec<Duration>,
    /// How many of them are in a row: the count begins anew after a pause.
    in_a_row: usize,
    /// Until when no code is taken.
    closed_until: Duration,
}

impl Watched {
    fn new(most: u32, pause: Duration) -> Result<Self, Box<dyn std::error::Error>> {
        let right = LockCode::parse(RIGHT.unwrap_or_default())?;
        let credential = CodeCredential::enroll_with_limit(&right, most);
        let keypad = Keypad::new(credential, pause);
        Ok(Self {
            without: keypad.clone(),
            keypad,
            most: usize::try_from(most)?,
            pause,
            now: Duration::ZERO,
            compared: Vec::new(),
            in_a_row: 0,
            closed_until: Duration::ZERO,
        })
    }

    /// Somebody types something, a while `after` the last time.
    fn types(&mut self, typed: Typed, after: Duration) {
        self.now += after;
        let said = self.keypad.check(typed.text(), self.now);
        if self.now < self.closed_until {
            // Whatever it is, the right code included.
            let left = self.closed_until.saturating_sub(self.now);
            assert_eq!(said, Checked::Closed { left }, "{typed:?}");
        } else {
            let wanted = match typed {
                Typed::Nothing => Checked::Missing,
                Typed::NoCode => Checked::Wrong,
                Typed::Right => {
                    self.compared.clear();
                    self.in_a_row = 0;
                    Checked::Right
                }
                Typed::Wrong => {
                    self.compared.push(self.now);
                    self.in_a_row += 1;
                    if self.in_a_row == self.most {
                        self.in_a_row = 0;
                        self.closed_until = self.now + self.pause;
                        Checked::Closed { left: self.pause }
                    } else {
                        Checked::Wrong
                    }
                }
            };
            assert_eq!(said, wanted, "{typed:?}");
        }
        // In no time as long as the pause more of them, unless a right one came in
        // between.
        let before = self.compared.len().checked_sub(self.most + 1);
        if let (Some(before), Some(last)) = (before, self.compared.last()) {
            assert!(last.saturating_sub(self.compared[before]) >= self.pause);
        }
        // What is no code has changed nothing.
        if let Typed::Right | Typed::Wrong = typed {
            assert_eq!(self.without.check(typed.text(), self.now), said);
        }
        // Whoever knows the code waits until the pause is over, and no longer.
        let mut later = self.keypad.clone();
        let opens = self.now.max(self.closed_until);
        assert_eq!(later.check(RIGHT, opens), Checked::Right);
    }
}

/// Everything that can happen in so many `steps`, each of them at once, in the
/// middle of the pause, or as long after the last one as the pause is.
fn whatever_happens(
    most: u32,
    steps: usize,
    typed: &[Typed],
) -> Result<usize, Box<dyn std::error::Error>> {
    let moment = Duration::from_nanos(1);
    let mut courses = 0;
    let mut open = vec![(Watched::new(most, moment * 2)?, 0)];
    while let Some((before, done)) = open.pop() {
        courses += 1;
        if done == steps {
            continue;
        }
        for &typed in typed {
            for moments in 0..=2 {
                let mut after = before.clone();
                after.types(typed, moment * moments);
                open.push((after, done + 1));
            }
        }
    }
    Ok(courses)
}

#[test]
fn after_too_many_wrong_codes_in_a_row_no_code_is_right_for_the_whole_pause() -> TestResult {
    let everything = [Typed::Nothing, Typed::NoCode, Typed::Wrong, Typed::Right];
    let mut courses = 0;
    for most in 1..=3 {
        courses += whatever_happens(most, 5, &everything)?;
    }
    // Only codes, and more of them.
    for most in 2..=4 {
        courses += whatever_happens(most, 7, &[Typed::Wrong, Typed::Right])?;
    }
    assert_eq!(
        courses,
        3 * (12_usize.pow(6) - 1) / 11 + 3 * (6_usize.pow(8) - 1) / 5
    );
    Ok(())
}

/// With the numbers of a door, and for a long time: whoever types there types a
/// wrong code more often than anything else, one after the other or once in a
/// while.
#[test]
fn it_is_the_same_at_a_door_where_somebody_goes_on_and_on() -> TestResult {
    let mut drawn = Drawn::new(4);
    let mut closed = 0;
    for _ in 0..200 {
        let mut door = Watched::new(CodeCredential::DEFAULT_MAX_FAILURES, FIVE_MINUTES)?;
        for _ in 0..1_000 {
            let typed = match drawn.below(16) {
                0 => Typed::Nothing,
                1 => Typed::NoCode,
                2 => Typed::Right,
                _ => Typed::Wrong,
            };
            let longest = match drawn.below(8) {
                0 => 400_000_000_000,
                1..=3 => 60_000_000_000,
                _ => 3_000_000_000,
            };
            door.types(typed, Duration::from_nanos(drawn.below(longest)));
            closed += usize::from(door.now < door.closed_until);
        }
    }
    assert!(closed > 100_000, "it was closed {closed} times");
    Ok(())
}

const FIVE_MINUTES: Duration = Duration::from_secs(300);

fn a_door() -> Result<Keypad, CodeError> {
    let credential = CodeCredential::enroll(&LockCode::parse("4711")?);
    Ok(Keypad::new(credential, FIVE_MINUTES))
}

/// In each second of the five minutes, and in the last moment of each.
#[test]
fn after_five_wrong_codes_in_a_row_nobody_gets_in_for_five_minutes() -> TestResult {
    let mut door = a_door()?;
    let began = Duration::from_secs(1_000);
    for _ in 0..4 {
        assert_eq!(door.check(Some("0815"), began), Checked::Wrong);
    }
    let fifth = door.check(Some("0815"), began);
    assert_eq!(fifth, Checked::Closed { left: FIVE_MINUTES });
    for second in 0..300 {
        for moment in [0, 999_999_999] {
            let since = Duration::new(second, moment);
            let left = FIVE_MINUTES.saturating_sub(since);
            let said = door.check(RIGHT, began + since);
            assert_eq!(said, Checked::Closed { left }, "after {since:?}");
        }
    }
    assert_eq!(door.check(RIGHT, began + FIVE_MINUTES), Checked::Right);
    Ok(())
}

#[test]
fn what_is_no_code_is_no_try() -> TestResult {
    let mut door = a_door()?;
    for typed in [
        "",
        "471",
        "47110815471108",
        "47 11",
        "+4711",
        "4711\n",
        "einszweidrei",
        "４７１１",
    ] {
        for _ in 0..10 {
            assert_eq!(
                door.check(Some(typed), Duration::ZERO),
                Checked::Wrong,
                "{typed:?}"
            );
            assert_eq!(door.check(None, Duration::ZERO), Checked::Missing);
        }
    }
    for _ in 0..4 {
        assert_eq!(door.check(Some("0815"), Duration::ZERO), Checked::Wrong);
    }
    assert_eq!(door.check(RIGHT, Duration::ZERO), Checked::Right);
    Ok(())
}

/// Two ask at almost the same time, and the later one is heard first. And times
/// at the end of what can be counted.
#[test]
fn no_time_that_somebody_says_opens_it_too_early() -> TestResult {
    let mut door = a_door()?;
    let now = Duration::from_secs(10);
    for _ in 0..5 {
        let _ = door.check(Some("0815"), now);
    }
    for (asked, left) in [(9, 300), (0, 300), (10, 300), (309, 1)] {
        let said = door.check(RIGHT, Duration::from_secs(asked));
        let left = Duration::from_secs(left);
        assert_eq!(said, Checked::Closed { left }, "{asked}");
    }
    assert_eq!(door.check(RIGHT, Duration::MAX), Checked::Right);

    let credential = CodeCredential::enroll_with_limit(&LockCode::parse("4711")?, 1);
    let mut for_ever = Keypad::new(credential, Duration::MAX);
    let _ = for_ever.check(Some("0815"), now);
    for at in [now, Duration::from_secs(u64::MAX), Duration::MAX] {
        let left = Duration::MAX.saturating_sub(at.saturating_sub(now));
        assert_eq!(for_ever.check(RIGHT, at), Checked::Closed { left });
    }
    Ok(())
}
