// SPDX-License-Identifier: Apache-2.0
//! The lines on their way to the output, which somebody else writes: a thread
//! that has nothing else to do.
//!
//! An output can stop taking lines, and nobody finds out before the next one: a
//! terminal in which somebody has pressed Ctrl-S, or a pipe whose reader looks at
//! something. Whoever has something to say does not wait for that. The lines wait,
//! up to [`MOST`] of them. What comes then is left out and counted, until there is
//! room for more than a line about that ([`ROOM_AGAIN`]).

use std::collections::VecDeque;
use std::io;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// How many lines wait. A home says so many in weeks.
const MOST: usize = 1000;

/// How many still wait when others can join them again.
const ROOM_AGAIN: usize = MOST / 2;

/// The lines that have not been written yet.
pub struct Output {
    waiting: Mutex<Waiting>,
    /// There is another line, or one has been written.
    changed: Condvar,
}

struct Waiting {
    lines: VecDeque<String>,
    /// How many had no room behind the last one of them.
    missing: usize,
    /// Whether one is being written that is not among them any more.
    is_writing: bool,
}

impl Output {
    pub const fn new() -> Self {
        Self {
            waiting: Mutex::new(Waiting {
                lines: VecDeque::new(),
                missing: 0,
                is_writing: false,
            }),
            changed: Condvar::new(),
        }
    }

    /// Has a thread give every line to `write`, one after the other, for as long
    /// as the program runs.
    ///
    /// # Errors
    /// The system has no thread for it.
    pub fn begin(&'static self, mut write: impl FnMut(&str) + Send + 'static) -> io::Result<()> {
        let thread = thread::Builder::new().name("log".to_owned());
        thread.spawn(move || {
            loop {
                let line = self.next();
                write(&line);
            }
        })?;
        Ok(())
    }

    /// `line` is to be written. This does not wait for that.
    pub fn put(&self, line: String) {
        let mut waiting = self.waiting();
        let most = if waiting.missing > 0 {
            ROOM_AGAIN
        } else {
            MOST
        };
        if waiting.lines.len() >= most {
            waiting.missing += 1;
            return;
        }
        let gap = waiting.gap();
        waiting.lines.extend(gap);
        waiting.lines.push_back(line);
        drop(waiting);
        self.changed.notify_all();
    }

    /// Waits until everything is written, but not longer than `patience`.
    pub fn wait(&self, patience: Duration) {
        let is_there_more = |waiting: &mut Waiting| {
            !waiting.lines.is_empty() || waiting.missing > 0 || waiting.is_writing
        };
        // Whoever has given up knows as much as whoever has not.
        drop(
            self.changed
                .wait_timeout_while(self.waiting(), patience, is_there_more),
        );
    }

    /// The next line, as soon as there is one. The one before is written.
    fn next(&self) -> String {
        let mut waiting = self.waiting();
        waiting.is_writing = false;
        self.changed.notify_all();
        loop {
            let line = waiting.lines.pop_front().or_else(|| waiting.gap());
            if let Some(line) = line {
                waiting.is_writing = true;
                return line;
            }
            let woken = self.changed.wait(waiting);
            waiting = woken.unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Waiting {
    /// The line that stands for those that had no room, if there are any.
    fn gap(&mut self) -> Option<String> {
        let missing = std::mem::take(&mut self.missing);
        let lines = match missing {
            0 => return None,
            1 => "1 line is".to_owned(),
            missing => format!("{missing} lines are"),
        };
        Some(format!(
            "{lines} missing here: whoever reads this log was too slow for them"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Instant;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// An output that takes a line whenever the test says so, and what it has
    /// taken.
    fn slow() -> io::Result<(&'static Output, Sender<()>, Receiver<String>)> {
        let output: &'static Output = Box::leak(Box::new(Output::new()));
        let (go, gone) = channel();
        let (taken, lines) = channel();
        output.begin(move |line| {
            if gone.recv().is_ok() {
                let _ = taken.send(line.to_owned());
            }
        })?;
        Ok((output, go, lines))
    }

    #[test]
    fn whoever_says_something_does_not_wait_and_what_is_missing_is_counted() -> TestResult {
        let (output, go, lines) = slow()?;
        output.put("0".to_owned());
        // Until the first one is taken out of the queue.
        while !output.waiting().lines.is_empty() {
            thread::yield_now();
        }
        let last = MOST + LATEST + 3;
        for number in 1..=last {
            output.put(number.to_string());
        }
        // It is not written, however long somebody waits for it.
        output.wait(Duration::from_millis(10));
        // The first ones are there, and so are the last ones: how it has begun, and
        // how it has ended.
        let numbers = |from: usize, to: usize| (from..=to).map(|number| number.to_string());
        let mut expected: Vec<String> = numbers(0, MOST).collect();
        expected.push(
            "3 lines are missing here: whoever reads this log was too slow for them".to_owned(),
        );
        expected.extend(numbers(MOST + 4, last));
        for line in expected {
            go.send(())?;
            assert_eq!(lines.recv()?, line);
        }
        output.put("again".to_owned());
        go.send(())?;
        assert_eq!(lines.recv()?, "again");
        Ok(())
    }

    /// A line about each of them would take the place of another one.
    #[test]
    fn there_are_few_lines_about_those_that_are_missing() -> TestResult {
        let (output, go, lines) = slow()?;
        output.put("first".to_owned());
        for _ in 0..=MOST + LATEST {
            output.put("more".to_owned());
        }
        // From now on somebody takes a line whenever there is another one.
        let mut taken = Vec::new();
        for _ in 0..2 * MOST {
            output.put("more".to_owned());
            go.send(())?;
            taken.push(lines.recv()?);
        }
        let about = taken.iter().filter(|line| line.contains("missing here"));
        assert_eq!(about.count(), 1);
        Ok(())
    }

    #[test]
    fn the_end_waits_for_the_last_line_and_for_the_gap() -> TestResult {
        let output: &'static Output = Box::leak(Box::new(Output::new()));
        let written = Arc::new(Mutex::new(Vec::new()));
        for number in 0..=MOST + LATEST {
            output.put(number.to_string());
        }
        let lines = written.clone();
        output.begin(move |line| {
            thread::sleep(Duration::from_micros(10));
            let mut lines = lines.lock().unwrap_or_else(PoisonError::into_inner);
            lines.push(line.to_owned());
        })?;
        output.wait(Duration::from_secs(60));
        let lines = written.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(lines.len(), MOST + LATEST + 1);
        assert!(
            lines[MOST].starts_with("1 line is missing here"),
            "{lines:?}"
        );
        assert_eq!(lines[MOST + LATEST], (MOST + LATEST).to_string());
        drop(lines);
        // Nothing to wait for.
        let begun = Instant::now();
        output.wait(Duration::from_secs(60));
        assert!(begun.elapsed() < Duration::from_secs(30));
        Ok(())
    }
}
