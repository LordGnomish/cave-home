// SPDX-License-Identifier: Apache-2.0
//! The log of the home: the standard output of the program, a line for each
//! thing there is to say.
//!
//! What the program says to the person at the hub, about the start, the stop and
//! the rules, is always there. What does not go as it should in the parts it is
//! made of, the home core and the engine for the rules, these say through
//! [`tracing`]: a condition without an answer, a device that is not there, a
//! rule that has failed. [`open`] puts that into the log as well, in the same
//! form, from the level on that `--log-level` names. What the control plane does
//! under the hood is there from `info` on ([`detail`]).
//!
//! - Only crates of this program are heard, whichever level a person has chosen.
//!   A library below them has words of its own, and at the last level it repeats
//!   what it has sent and received. Those that write through the crate `log`
//!   have nobody who reads that.
//! - A line is one line and not endless, whatever a device or a person has put
//!   into it.
//! - Nobody waits for the output. A terminal or a pipe can stop taking lines, and
//!   the home goes on ([`output`]).
//! - What the household has as a secret is in none of these lines ([`hide`]).
//! - The same warning or error comes once in an hour. A rule with a mistake in
//!   its condition says so whenever a sensor reports, and a light that waits
//!   for the next movement whenever somebody passes.
//!
//! It has a [`Subscriber`] of its own instead of `tracing-subscriber`: that
//! would bring more crates into the program, and the form of the lines, the
//! choice of the crates and the hour would have to be written for it all the
//! same.

mod output;

use crate::config::LogLevel;
use cave_home_configuration::Configuration;
use output::Output;
use std::collections::VecDeque;
use std::fmt::{self, Write as _};
use std::io::{self, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// What the names of the crates of this program begin with.
const OURS: &str = "cave_home";

/// The longest line of a part, in characters.
const LONGEST: usize = 500;

/// How long a warning or an error is not repeated.
const HOUR: Duration = Duration::from_secs(60 * 60);

/// How many lines are remembered for that, the latest ones.
const REMEMBERED: usize = 100;

/// How long the end of the program waits for an output that takes nothing.
const LAST: Duration = Duration::from_secs(2);

static OUTPUT: Output = Output::new();

/// Whether the output of this process is the log ([`open`]).
static IS_OPEN: AtomicBool = AtomicBool::new(false);

/// What the home of this process has as secrets ([`hide`]).
static HIDING: RwLock<Option<Arc<Configuration>>> = RwLock::new(None);

/// Take the output of this process for the log of the home, and put into it
/// what the parts of the home say, from `level` on. The program does that once.
///
/// A process that runs homes for another reason leaves it out. Their lines are
/// printed then like everything else, so that those of a test stay with it.
pub fn open(level: LogLevel) {
    // The home does not depend on it: when nobody reads the log any more, or there
    // is no room for it, the line is lost and the home goes on.
    let begun = OUTPUT.begin(|line| {
        let _ = writeln!(io::stdout(), "cave-home: {line}");
    });
    // Without a thread for it everybody writes their own.
    IS_OPEN.store(begun.is_ok(), Ordering::Relaxed);
    // An error would say that the parts have a log already.
    let _ = tracing::subscriber::set_global_default(from_parts(level, log_line));
}

/// From now on nothing that is a secret in `settings` is in what the parts of the
/// home say: its name is there instead. An adapter knows the password it signs in
/// with, and a device may give it back.
pub(crate) fn hide(settings: Arc<Configuration>) {
    if IS_OPEN.load(Ordering::Relaxed) {
        *HIDING.write().unwrap_or_else(PoisonError::into_inner) = Some(settings);
    }
}

/// `line` without secrets.
fn hidden(line: &str) -> String {
    let hiding = HIDING.read().unwrap_or_else(PoisonError::into_inner);
    hiding
        .as_ref()
        .map_or_else(|| line.to_owned(), |hiding| hiding.without_secrets(line))
}

/// Wait until everything in the log is written, before the program ends or says
/// something on another way.
pub fn close() {
    if IS_OPEN.load(Ordering::Relaxed) {
        OUTPUT.wait(LAST);
    }
}

/// Write `line` to the log. Whoever does that waits for nobody.
pub(crate) fn log_line(line: &str) {
    if IS_OPEN.load(Ordering::Relaxed) {
        OUTPUT.put(line.to_owned());
    } else {
        println!("cave-home: {line}");
    }
}

/// Write `line` to the log if it has details: it is about a part under the
/// hood, whose name says nothing to a household (Charter §6.3).
pub(crate) fn detail(line: &str) {
    tracing::info!("{line}");
}

/// `text` in one line, and no longer than `longest` characters.
pub(crate) fn one_line(text: &str, longest: usize) -> String {
    let mut line: String = text
        .chars()
        .take(longest)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.chars().nth(longest).is_some() {
        line.push('…');
    }
    line
}

/// Hands what the parts of the home say, from `level` on, to `write`, a line
/// for each.
pub fn from_parts<W>(level: LogLevel, write: W) -> impl Subscriber + Send + Sync
where
    W: Fn(&str) + Send + Sync + 'static,
{
    let level = match level {
        LogLevel::Error => Level::ERROR,
        LogLevel::Warn => Level::WARN,
        LogLevel::Info => Level::INFO,
        LogLevel::Debug => Level::DEBUG,
        LogLevel::Trace => Level::TRACE,
    };
    FromParts {
        level,
        write,
        recent: Mutex::default(),
    }
}

struct FromParts<W> {
    level: Level,
    write: W,
    recent: Mutex<Recent>,
}

impl<W: Fn(&str) + 'static> Subscriber for FromParts<W> {
    fn enabled(&self, about: &Metadata<'_>) -> bool {
        about.is_event() && *about.level() <= self.level && about.target().starts_with(OURS)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(self.level.into())
    }

    fn event(&self, event: &Event<'_>) {
        let mut said = Said::default();
        event.record(&mut said);
        // In this order: a secret that is cut in two is none any more for whoever
        // looks for it.
        let line = one_line(&hidden(&said.line()), LONGEST);
        let is_news = *event.metadata().level() > Level::WARN || {
            let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
            recent.is_news(&line, Instant::now())
        };
        if is_news {
            (self.write)(&line);
        }
    }

    // Spans are not enabled, so nothing is asked about them.
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

/// What an event says: its message, and what else it has with its name.
#[derive(Default)]
struct Said {
    message: String,
    others: String,
}

impl Said {
    fn line(self) -> String {
        if self.others.is_empty() {
            self.message
        } else {
            format!("{} ({})", self.message, self.others)
        }
    }
}

impl Visit for Said {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        // Writing to a text does not fail.
        let _ = if field.name() == "message" {
            write!(self.message, "{value:?}")
        } else {
            let comma = if self.others.is_empty() { "" } else { ", " };
            write!(self.others, "{comma}{}: {value:?}", field.name())
        };
    }

    /// Without the quotation marks `Debug` has for it.
    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_debug(field, &format_args!("{value}"));
    }
}

/// The lines of the last [`HOUR`], the oldest first.
#[derive(Default)]
struct Recent(VecDeque<(Instant, String)>);

impl Recent {
    /// Whether `line` has not been there in the hour before `now`. It has been
    /// from then on.
    fn is_news(&mut self, line: &str, now: Instant) -> bool {
        let is_over = |then: Instant| now.duration_since(then) >= HOUR;
        while self.0.front().is_some_and(|(then, _)| is_over(*then)) {
            self.0.pop_front();
        }
        if self.0.iter().any(|(_, recent)| recent == line) {
            return false;
        }
        if self.0.len() == REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back((now, line.to_owned()));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing::subscriber::with_default;

    /// What is in a log from `level` on when `what` is done.
    fn lines(level: LogLevel, what: impl FnOnce()) -> Vec<String> {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let writer = lines.clone();
        let write = move |line: &str| {
            let mut lines = writer.lock().unwrap_or_else(PoisonError::into_inner);
            lines.push(line.to_owned());
        };
        with_default(from_parts(level, write), what);
        let mut lines = lines.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut lines)
    }

    #[test]
    fn each_level_has_those_before_it() {
        // As long as there is a log that hears everything, `tracing` asks the
        // others about everything too.
        let _everything = tracing::Dispatch::new(from_parts(LogLevel::Trace, |_| {}));
        let all = ["error", "warn", "info", "debug", "trace"];
        let levels = [
            LogLevel::Error,
            LogLevel::Warn,
            LogLevel::Info,
            LogLevel::Debug,
            LogLevel::Trace,
        ];
        for (index, level) in levels.into_iter().enumerate() {
            let said = lines(level, || {
                tracing::trace!(target: "cave_home_hub", "trace");
                tracing::debug!(target: "cave_home_hub", "debug");
                tracing::info!(target: "cave_home_hub", "info");
                tracing::warn!(target: "cave_home_hub", "warn");
                tracing::error!(target: "cave_home_hub", "error");
            });
            let mut expected = all[..=index].to_vec();
            expected.reverse();
            assert_eq!(said, expected, "{level:?}");
        }
    }

    #[test]
    fn only_the_crates_of_this_program_are_heard() {
        let said = lines(LogLevel::Trace, || {
            tracing::error!(target: "hyper::proto", "headers: cookie: 1234");
            tracing::error!(target: "home", "somebody else");
            tracing::error!("this crate");
            tracing::error!(target: "cave_home_automation::engine", "another one");
            let span = tracing::error_span!(target: "cave_home_hub", "a span");
            span.in_scope(|| tracing::error!(target: "cave_home_hub", "in a span"));
        });
        assert_eq!(said, ["this crate", "another one", "in a span"]);
    }

    /// A connection to a device begins with a request, and the libraries that
    /// write and read it have all of it in their words at the last level.
    #[test]
    fn a_library_is_not_heard_at_any_level() {
        macro_rules! say {
            ($($library:literal),+) => {$(
                tracing::trace!(target: $library, "GET /events HTTP/1.1, all of it");
                tracing::error!(target: $library, "the connection is closed");
            )+};
        }
        let said = lines(LogLevel::Trace, || {
            say!(
                "h2::client",
                "hyper::proto::h1::io",
                "hyper_util::client::legacy::pool",
                "reqwest::connect",
                "rustls::client::hs",
                "tokio_tungstenite",
                "tungstenite::handshake::client"
            );
            tracing::trace!("this crate");
        });
        assert_eq!(said, ["this crate"]);
    }

    #[test]
    fn what_an_event_has_besides_its_message_stands_in_brackets() {
        let said = lines(LogLevel::Warn, || {
            tracing::warn!("no more than that");
            tracing::warn!(rule = %"Stairs", "a rule");
            tracing::warn!(rule = "Stairs", steps = 3, is_on = true, "a rule");
            tracing::warn!(rule = ?"Stairs", "a rule");
        });
        let expected = [
            "no more than that",
            "a rule (rule: Stairs)",
            "a rule (rule: Stairs, steps: 3, is_on: true)",
            "a rule (rule: \"Stairs\")",
        ];
        assert_eq!(said, expected);
    }

    #[test]
    fn a_line_is_one_line_and_not_endless() {
        let long = "ğ".repeat(LONGEST);
        let said = lines(LogLevel::Warn, || {
            tracing::warn!("a\nb\r\tc\u{7}");
            tracing::warn!("{long}");
            tracing::warn!("{long}!");
        });
        let expected = ["a b  c ", &long, &format!("{long}…")];
        assert_eq!(said, expected);
    }

    #[test]
    fn a_warning_is_not_repeated_and_everything_else_is() {
        let said = lines(LogLevel::Trace, || {
            for _ in 0..2 {
                tracing::error!("failed");
                tracing::warn!("still running");
                tracing::info!("back again");
                tracing::debug!("asked");
                tracing::trace!("looked");
            }
        });
        let twice = ["back again", "asked", "looked"];
        let expected = [&["failed", "still running"], &twice[..], &twice[..]].concat();
        assert_eq!(said, expected);
    }

    #[test]
    fn the_same_line_comes_once_in_an_hour() {
        let start = Instant::now();
        let mut recent = Recent::default();
        let mut is_news = |line, seconds| recent.is_news(line, start + seconds);
        let seconds = Duration::from_secs;
        assert!(is_news("a", seconds(0)));
        assert!(!is_news("a", seconds(0)));
        assert!(is_news("b", seconds(1800)));
        assert!(!is_news("a", seconds(3599)));
        // It counts from the line that was written.
        assert!(is_news("a", seconds(3600)));
        assert!(!is_news("b", seconds(3600)));
        assert!(!is_news("a", seconds(5400)));
        assert!(is_news("b", seconds(5400)));
    }

    #[test]
    fn a_hundred_lines_are_remembered() {
        let now = Instant::now();
        let mut recent = Recent::default();
        for number in 0..REMEMBERED {
            assert!(recent.is_news(&number.to_string(), now));
        }
        assert!(!recent.is_news("0", now));
        // One more, and the oldest is forgotten.
        assert!(recent.is_news("one more", now));
        assert!(!recent.is_news("1", now));
        assert!(recent.is_news("0", now));
        assert_eq!(recent.0.len(), REMEMBERED);
    }
}
