// SPDX-License-Identifier: Apache-2.0
//! Why something that somebody has asked for on a page was not done.
//!
//! Whoever has pressed a button reads what helps them ([`Problem`]). What the
//! device or the home has said about it is for whoever looks after the hub, and
//! goes to the log ([`Refusals`]).

use crate::settings::Log;
use crate::words;
use cave_home_hub::command::Code;
use cave_home_hub::{ControlError, HassError};
use cave_home_portal::page::Problem;
use parking_lot::Mutex;
use std::time::Duration;
use tokio::time::Instant;

/// How long the log does not say the same thing again. Whoever moves the slider
/// of a lamp without power asks three times a second.
const BETWEEN_LINES: Duration = Duration::from_secs(60);

/// How many different things the log says in that time.
const MOST_LINES: usize = 32;

/// As much of a reason goes to the log. It can come from a device.
const LONGEST_REASON: usize = 400;

/// Why something was not done.
#[derive(Debug, PartialEq, Eq)]
pub struct Refusal {
    /// What a person reads about it.
    pub problem: Problem,
    /// What the log says, if there is more to say.
    pub reason: Option<String>,
}

impl From<Problem> for Refusal {
    fn from(problem: Problem) -> Self {
        let reason = None;
        Self { problem, reason }
    }
}

impl Refusal {
    /// `problem`, and for the log the `error` of the service that was called.
    pub fn because(problem: Problem, error: &HassError) -> Self {
        let reason = Some(error.to_string());
        Self { problem, reason }
    }

    /// Nobody has heard anything from `what` for this `time`.
    pub fn no_answer(problem: Problem, what: &str, time: Duration) -> Self {
        let seconds = time.as_secs();
        let reason = Some(format!("{what}: no answer within {seconds} seconds"));
        Self { problem, reason }
    }

    /// The lock or the alarm `id` has had too many codes, and was not asked with
    /// the next one.
    pub fn no_more_codes(id: &str) -> Self {
        let why = "it has had five codes that did not work, so the next one has to wait";
        Self {
            problem: no_code_now(id),
            reason: Some(format!("{id}: {why}")),
        }
    }

    /// Why the device `id` was not asked, or has not done it: the error of a
    /// service that is for this device alone.
    pub fn of_a_device(id: &str, error: &HassError) -> Self {
        let problem = match error {
            HassError::Other(why) => why
                .strip_prefix(&format!("{id}: "))
                .map_or(Problem::Hub, |said| meant(id, said)),
            HassError::ServiceNotFound { .. } => Problem::NotPossible,
            _ => Problem::Hub,
        };
        Self::because(problem, error)
    }

    /// The same for the lock or the alarm `id`, which was asked with this `code`.
    /// The reason does not have it: a lock may repeat what somebody has typed.
    pub fn of_a_code(mut self, id: &str, code: &str) -> Self {
        if self.problem == Problem::WrongCode {
            let what = if is_an_alarm(id) { "alarm" } else { "lock" };
            self.reason = Some(format!("{id}: the code does not suit the {what}"));
        } else if !code.is_empty() {
            // An empty one would be between all letters.
            self.reason = self.reason.map(|reason| reason.replace(code, "…"));
        }
        self
    }
}

/// What a person can do when `said` is the error of the device `id`. A service
/// hands it on as text.
///
/// The home says for sure that it was the code, and so does a lock that has
/// looked at it and has a kind of [`ControlError`] for that. What else a lock says
/// is about the bolt, its batteries or the way to it, and there is no other mode
/// or number that somebody could ask it for.
fn meant(id: &str, said: &str) -> Problem {
    let is = |error: ControlError| said == error.to_string();
    let begins_with = |error: &ControlError| said.starts_with(&error.to_string());
    let takes_codes = id.starts_with("lock.") || is_an_alarm(id);
    if begins_with(&NO_WAY) {
        Problem::SilentDevice
    } else if begins_with(&NOT_DONE) {
        Problem::NotDone
    } else if begins_with(&NO_CODE_NOW) {
        no_code_now(id)
    } else if said == Code::UNSUITABLE || begins_with(&WRONG_CODE) {
        Problem::WrongCode
    } else if takes_codes && said != Code::UNREADABLE_FORMAT && !is(ControlError::NotSupported) {
        Problem::NotDone
    } else {
        Problem::NotPossible
    }
}

/// A lock and an alarm have sentences of their own for that.
fn no_code_now(id: &str) -> Problem {
    if is_an_alarm(id) {
        Problem::TooManyCodesForTheAlarm
    } else {
        Problem::TooManyCodes
    }
}

fn is_an_alarm(id: &str) -> bool {
    id.starts_with("alarm_control_panel.")
}

/// There is no way to a device, for a reason that is still to come.
const NO_WAY: ControlError = ControlError::Unreachable(String::new());

/// It was asked, and has not done it, for a reason that is still to come.
const NOT_DONE: ControlError = ControlError::NotDone(String::new());

/// The same for a code that is not the one, and for a device that takes none now.
const WRONG_CODE: ControlError = ControlError::WrongCode(String::new());
const NO_CODE_NOW: ControlError = ControlError::NoCodeNow(String::new());

/// Tells the log why something was not done, now and then.
pub struct Refusals {
    log: Log,
    /// What it has said lately, and when.
    said: Mutex<Vec<(String, Instant)>>,
}

impl Refusals {
    pub const fn new(log: Log) -> Self {
        Self {
            log,
            said: Mutex::new(Vec::new()),
        }
    }

    /// Say why `refusal` was one, unless that was said a moment ago.
    pub fn tell(&self, refusal: &Refusal) {
        if let Some(reason) = &refusal.reason {
            self.say(reason, words::button_did_not_work);
        }
    }

    /// Say why the page about new devices has nothing to show, unless that was said a
    /// moment ago.
    pub fn no_new_devices(&self, reason: &str) {
        self.say(reason, words::cannot_say_what_is_new);
    }

    fn say(&self, reason: &str, sentence: fn(&str) -> String) {
        let reason = in_a_line(reason);
        let now = Instant::now();
        let is_recent = |at: Instant| now.saturating_duration_since(at) < BETWEEN_LINES;
        let mut said = self.said.lock();
        said.retain(|(_, at)| is_recent(*at));
        if said.len() == MOST_LINES || said.iter().any(|(before, _)| *before == reason) {
            return;
        }
        said.push((reason.clone(), now));
        drop(said);
        self.log.line(&sentence(&reason));
    }
}

/// `reason` as a part of one line, whatever a device has written into it.
fn in_a_line(reason: &str) -> String {
    let one_line = reason.replace(char::is_control, " ");
    let beginning: String = one_line.chars().take(LONGEST_REASON).collect();
    // "It cannot be reached:", and no reason why.
    beginning.trim_end_matches([' ', ':']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::{BETWEEN_LINES, LONGEST_REASON, MOST_LINES, Refusal, Refusals};
    use crate::testing::Lines;
    use cave_home_hub::command::Code;
    use cave_home_hub::{ControlError, HassError, Refused};
    use cave_home_portal::page::Problem;
    use std::time::Duration;
    use tokio::time::advance;

    /// A refusal for this reason.
    fn because(reason: impl Into<String>) -> Refusal {
        Refusal {
            problem: Problem::NotPossible,
            reason: Some(reason.into()),
        }
    }

    #[test]
    fn a_person_reads_what_helps() {
        let of_the_device = |error: ControlError| HassError::msg(format!("light.a: {error}"));
        let nobody_there = HassError::ServiceNotFound {
            domain: "light".to_owned(),
            service: "sing".to_owned(),
        };
        for (error, problem) in [
            (
                of_the_device(ControlError::Unreachable("no power".to_owned())),
                Problem::SilentDevice,
            ),
            (
                of_the_device(ControlError::NotSupported),
                Problem::NotPossible,
            ),
            (
                of_the_device(ControlError::Unsuitable("too bright".to_owned())),
                Problem::NotPossible,
            ),
            (
                of_the_device(ControlError::NotDone("it is stuck".to_owned())),
                Problem::NotDone,
            ),
            // Nothing in the home does this.
            (nobody_there, Problem::NotPossible),
            (HassError::msg(Refused::Stopped), Problem::Hub),
            // The page and the home do not agree on what a call looks like.
            (
                HassError::ServiceValidationError("light.a: what?".to_owned()),
                Problem::Hub,
            ),
            // It is about another device.
            (HassError::msg("light.b: the device is away"), Problem::Hub),
        ] {
            let refusal = Refusal::of_a_device("light.a", &error);
            assert_eq!(refusal.problem, problem, "{error}");
            assert_eq!(refusal.reason, Some(error.to_string()));
        }
    }

    /// The home says that a code does not suit. What a lock says itself can be
    /// about the code or about anything else, and goes to the log without the
    /// code.
    #[test]
    fn a_lock_that_was_asked_with_a_code() {
        let of_the_lock = |error: ControlError| HassError::msg(format!("lock.a: {error}"));
        let says = |why: &str| of_the_lock(ControlError::Unsuitable(why.to_owned()));
        for (error, code, problem, reason) in [
            (
                says(Code::UNSUITABLE),
                "2580",
                Problem::WrongCode,
                "lock.a: the code does not suit the lock",
            ),
            // Somebody has typed nothing at all.
            (
                says(Code::UNSUITABLE),
                "",
                Problem::WrongCode,
                "lock.a: the code does not suit the lock",
            ),
            (
                says("2580 is not it, 25 80 neither"),
                "2580",
                Problem::NotDone,
                "lock.a: … is not it, 25 80 neither",
            ),
            // The lock has looked at the code itself.
            (
                of_the_lock(ControlError::WrongCode("2580 is not it".to_owned())),
                "2580",
                Problem::WrongCode,
                "lock.a: the code does not suit the lock",
            ),
            (
                of_the_lock(ControlError::NoCodeNow("wait 5 min".to_owned())),
                "2580",
                Problem::TooManyCodes,
                "lock.a: the device takes no code for a while: wait 5 min",
            ),
            (
                says("the bolt is jammed"),
                "",
                Problem::NotDone,
                "lock.a: the bolt is jammed",
            ),
            (
                of_the_lock(ControlError::Unreachable("asleep 2580".to_owned())),
                "2580",
                Problem::SilentDevice,
                "lock.a: the device cannot be reached: asleep …",
            ),
            // No other code would change that.
            (
                of_the_lock(ControlError::NotSupported),
                "2580",
                Problem::NotPossible,
                "lock.a: the device cannot do that",
            ),
            (
                says(Code::UNREADABLE_FORMAT),
                "2580",
                Problem::NotPossible,
                &*format!("lock.a: {}", Code::UNREADABLE_FORMAT),
            ),
            (
                HassError::msg(Refused::Stopped),
                "2580",
                Problem::Hub,
                &*Refused::Stopped.to_string(),
            ),
        ] {
            let refusal = Refusal::of_a_device("lock.a", &error).of_a_code("lock.a", code);
            assert_eq!(refusal.problem, problem, "{error}");
            assert_eq!(refusal.reason.as_deref(), Some(reason));
        }
        let refusal = Refusal::from(Problem::OldPage).of_a_code("lock.a", "2580");
        assert_eq!(refusal, Problem::OldPage.into());
    }

    /// What an alarm of another maker says is about the code or anything else, as
    /// with a lock.
    #[test]
    fn an_alarm_that_was_asked_with_a_code() {
        let id = "alarm_control_panel.house";
        for (why, problem, reason) in [
            (
                Code::UNSUITABLE,
                Problem::WrongCode,
                "the code does not suit the alarm",
            ),
            ("2580 is not it", Problem::NotDone, "… is not it"),
        ] {
            let error = ControlError::Unsuitable(why.to_owned());
            let error = HassError::msg(format!("{id}: {error}"));
            let refusal = Refusal::of_a_device(id, &error).of_a_code(id, "2580");
            assert_eq!(refusal.problem, problem, "{error}");
            assert_eq!(refusal.reason, Some(format!("{id}: {reason}")));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_log_says_the_same_thing_once_a_minute() {
        let lines = Lines::default();
        let refusals = Refusals::new(lines.log());
        let tell = |reason: &str| {
            refusals.tell(&because(reason));
            lines.take().len()
        };
        assert_eq!((tell("a"), tell("a"), tell("b")), (1, 0, 1));
        advance(Duration::from_millis(59_999)).await;
        assert_eq!((tell("a"), tell("c")), (0, 1));
        advance(Duration::from_millis(1)).await;
        assert_eq!((tell("a"), tell("c")), (1, 0));
        refusals.tell(&Problem::OldPage.into());
        assert_eq!(lines.take(), [""; 0]);
    }

    #[tokio::test(start_paused = true)]
    async fn there_is_an_end_to_what_the_log_says_in_a_minute() {
        let lines = Lines::default();
        let refusals = Refusals::new(lines.log());
        for number in 0..3 * MOST_LINES {
            refusals.tell(&because(number.to_string()));
        }
        assert_eq!(lines.take().len(), MOST_LINES);
        advance(BETWEEN_LINES).await;
        refusals.tell(&because("one more"));
        assert_eq!(lines.take().len(), 1);
    }

    #[test]
    fn a_reason_is_one_line_with_an_end() {
        let lines = Lines::default();
        let refusals = Refusals::new(lines.log());
        let long = "ş".repeat(3 * LONGEST_REASON);
        for (reason, end) in [
            ("two\nlines\r\u{1b}[1m", ": two lines  [1m"),
            ("it cannot be reached: ", ": it cannot be reached"),
            (&*long, &*format!(": {}", &long[..2 * LONGEST_REASON])),
        ] {
            refusals.tell(&because(reason));
            let said = lines.take();
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].ends_with(end), "{said:?}");
        }
    }
}
