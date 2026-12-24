// SPDX-License-Identifier: Apache-2.0
//! How many questions the maker answers, and for whom they are kept.
//!
//! The maker counts the calls of a client in windows: one opens with the first
//! call, and when its limit is reached nothing is answered until it closes.
//! The 1450 calls in 24 hours are in the questions and answers of the developer
//! portal (<https://developer.viessmann-climatesolutions.com/start/faq.html>).
//! The 120 calls in ten minutes are what users of the API report; the portal
//! does not name them there.
//!
//! The home asks by itself only until nine tenths of a window are used. The rest
//! is for what people and their rules want of the heat pump, and half of that also
//! for a look at what has become of it.

use super::super::files;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The file in the data folder: a restart does not open a new window.
pub const FILE_NAME: &str = "heat-pump-calls.json";

const TEN_MINUTES: i64 = 10 * 60;
const DAY: i64 = 24 * 60 * 60;

/// It is written every so many calls, so that the disk lives longer.
const SAVED_EVERY: u32 = 10;

/// For whom a call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// The home looks how things are.
    Home,
    /// The home looks what a command of somebody has done.
    Afterwards,
    /// Somebody waits for it.
    Somebody,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
struct Window {
    opened: i64,
    calls: u32,
}

impl Window {
    const fn is_over(&self, length: i64, now: i64) -> bool {
        now >= self.opened.saturating_add(length) || now < self.opened
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
struct Windows {
    short: Window,
    day: Window,
    /// The maker has said itself that it answers nothing until then.
    closed_until: i64,
    /// Whether the home knows that there were no others: it was stopped, and did
    /// not end otherwise.
    #[serde(default)]
    is_complete: bool,
}

pub struct Budget {
    path: PathBuf,
    limits: [(i64, u32); 2],
    windows: Windows,
    unsaved: u32,
    /// Whether the file has one of this start already.
    is_begun: bool,
}

impl Budget {
    /// What is left of the calls, by the file at `path`.
    pub fn open(path: PathBuf, in_ten_minutes: u32, in_a_day: u32) -> Self {
        // Without a file that makes sense it counts from the beginning. If that
        // is wrong, the maker says so.
        let content = files::read(&path).ok().flatten();
        let windows: Option<Windows> =
            content.and_then(|content| serde_json::from_slice(&content).ok());
        let mut windows = windows.unwrap_or_default();
        if windows.day.calls > 0 && !windows.is_complete {
            // Those that may have been made since it was written.
            for window in [&mut windows.short, &mut windows.day] {
                window.calls = window.calls.saturating_add(SAVED_EVERY - 1);
            }
        }
        windows.is_complete = false;
        Self {
            path,
            limits: [(TEN_MINUTES, in_ten_minutes), (DAY, in_a_day)],
            windows,
            unsaved: 0,
            is_begun: false,
        }
    }

    /// Count a call at `now`, in seconds since 1970.
    ///
    /// # Errors
    /// There is none left for `who`: this is when there is one again.
    pub fn take(&mut self, who: Who, now: i64) -> Result<(), i64> {
        // Never longer than a day, also if the clock has been set.
        let closed_until = self.windows.closed_until.min(now + DAY);
        if now < closed_until {
            return Err(closed_until);
        }
        let windows = [&mut self.windows.short, &mut self.windows.day];
        for (window, (length, limit)) in windows.into_iter().zip(self.limits) {
            let is_over = window.is_over(length, now);
            if is_over {
                *window = Window {
                    opened: now,
                    calls: 0,
                };
            }
            let limit = match who {
                Who::Home => limit - limit / 10,
                Who::Afterwards => limit - limit / 20,
                Who::Somebody => limit,
            };
            if window.calls >= limit {
                return Err(window.opened.saturating_add(length));
            }
        }
        self.windows.short.calls += 1;
        self.windows.day.calls += 1;
        self.unsaved += 1;
        if self.unsaved >= SAVED_EVERY {
            self.save();
        } else if !self.is_begun {
            // From now on the file says that there may be more of them.
            self.write();
        }
        self.is_begun = true;
        Ok(())
    }

    /// Whether there is a call left for somebody who waits.
    pub fn is_open_for_somebody(&self, now: i64) -> bool {
        let windows = [self.windows.short, self.windows.day];
        let mut windows = windows.into_iter().zip(self.limits);
        now >= self.windows.closed_until
            && windows.all(|(window, (length, limit))| {
                window.calls < limit || window.is_over(length, now)
            })
    }

    /// The maker answers nothing until `until`.
    pub fn close(&mut self, until: i64) {
        self.windows.closed_until = until;
        self.save();
    }

    pub fn save(&mut self) {
        if self.unsaved == 0 && self.windows == Windows::default() {
            return;
        }
        self.unsaved = 0;
        self.write();
    }

    /// There are no more calls: the next start begins with exactly these.
    pub fn stop(&mut self) {
        self.windows.is_complete = true;
        self.save();
    }

    fn write(&self) {
        // It is only for the next start, and the maker counts as well.
        if let Ok(content) = serde_json::to_vec(&self.windows) {
            let _ = files::write(&self.path, &content);
        }
    }

    /// How many seconds have to be between two looks at `devices` heat pumps, so
    /// that the calls last for the whole day. `others` are the calls the home
    /// makes for something else in a day.
    pub fn seconds_between(&self, devices: usize, others: u32) -> u64 {
        let [_, (_, day)] = self.limits;
        let free = u64::from((day - day / 10).saturating_sub(others).max(1));
        let devices = u64::try_from(devices).unwrap_or(1).max(1);
        (DAY.unsigned_abs() * devices).div_ceil(free)
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, DAY, TEN_MINUTES, Who};
    use std::path::PathBuf;

    const NOON: i64 = 1_770_000_000;

    fn budget(name: &str, in_ten_minutes: u32, in_a_day: u32) -> (Budget, PathBuf) {
        let name = format!("cave-home-hvac-calls-{}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&path);
        (Budget::open(path.clone(), in_ten_minutes, in_a_day), path)
    }

    #[test]
    fn a_tenth_of_the_calls_is_for_people() {
        let (mut budget, path) = budget("tenth", 10, 1000);
        for _ in 0..9 {
            assert_eq!(budget.take(Who::Home, NOON), Ok(()));
        }
        assert_eq!(budget.take(Who::Home, NOON + 1), Err(NOON + TEN_MINUTES));
        assert_eq!(budget.take(Who::Somebody, NOON + 1), Ok(()));
        assert_eq!(
            budget.take(Who::Somebody, NOON + 1),
            Err(NOON + TEN_MINUTES)
        );
        assert_eq!(budget.take(Who::Home, NOON + TEN_MINUTES), Ok(()));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_day_counts_as_well_and_so_does_what_the_maker_says() {
        let (mut budget, path) = budget("day", 100, 20);
        for call in 0..18 {
            assert_eq!(budget.take(Who::Home, NOON + call * TEN_MINUTES), Ok(()));
        }
        assert_eq!(
            budget.take(Who::Home, NOON + 18 * TEN_MINUTES),
            Err(NOON + DAY)
        );
        assert_eq!(budget.take(Who::Home, NOON + DAY), Ok(()));
        budget.close(NOON + DAY + 500);
        assert_eq!(
            budget.take(Who::Somebody, NOON + DAY + 1),
            Err(NOON + DAY + 500)
        );
        assert_eq!(budget.take(Who::Somebody, NOON + DAY + 500), Ok(()));
        let _ = std::fs::remove_file(path);
    }

    /// A small computer may start in 1970 and hear a moment later what time it is,
    /// or the other way round.
    #[test]
    fn a_window_of_the_future_is_none() {
        let (mut budget, path) = budget("clock", 10, 1000);
        while budget.take(Who::Somebody, NOON).is_ok() {}
        assert_eq!(budget.take(Who::Somebody, 600), Ok(()));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_restart_does_not_bring_new_calls() {
        let (mut budget, path) = budget("restart", 100, 100);
        for _ in 0..25 {
            assert_eq!(budget.take(Who::Home, NOON), Ok(()));
        }
        // It was written after the twentieth, and there may have been nine more.
        let mut after = Budget::open(path.clone(), 100, 100);
        let left = (0..100).take_while(|_| after.take(Who::Somebody, NOON).is_ok());
        assert_eq!(left.count(), 71);
        let _ = std::fs::remove_file(path);
    }

    /// The home was stopped, and knows how many there were.
    #[test]
    fn a_stop_that_was_a_good_one_costs_no_calls() {
        let (mut budget, path) = budget("stop", 100, 100);
        for _ in 0..12 {
            for _ in 0..3 {
                assert_eq!(budget.take(Who::Somebody, NOON), Ok(()));
            }
            budget.stop();
            budget = Budget::open(path.clone(), 100, 100);
        }
        let left = (0..100).take_while(|_| budget.take(Who::Somebody, NOON).is_ok());
        assert_eq!(left.count(), 64);
        let _ = std::fs::remove_file(path);
    }

    /// It was stopped, and the next time the power went.
    #[test]
    fn a_good_stop_counts_until_the_next_start() {
        let (mut budget, path) = budget("then-power", 100, 100);
        assert_eq!(budget.take(Who::Somebody, NOON), Ok(()));
        budget.stop();
        budget = Budget::open(path.clone(), 100, 100);
        assert_eq!(budget.take(Who::Somebody, NOON), Ok(()));
        budget = Budget::open(path.clone(), 100, 100);
        let left = (0..100).take_while(|_| budget.take(Who::Somebody, NOON).is_ok());
        assert_eq!(left.count(), 89);
        let _ = std::fs::remove_file(path);
    }

    /// The power went after a few of them.
    #[test]
    fn the_first_calls_of_a_start_count_whatever_happens() {
        let (mut budget, path) = budget("power", 100, 100);
        for _ in 0..4 {
            for _ in 0..3 {
                assert_eq!(budget.take(Who::Somebody, NOON), Ok(()));
            }
            budget = Budget::open(path.clone(), 100, 100);
        }
        let left = (0..100).take_while(|_| budget.take(Who::Somebody, NOON).is_ok());
        assert!(left.count() <= 88);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_calls_last_for_the_day() {
        let (budget, _) = budget("pace", 120, 1450);
        assert_eq!(budget.seconds_between(1, 96), 72);
        assert_eq!(budget.seconds_between(3, 96), 215);
    }
}
