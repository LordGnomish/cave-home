// SPDX-License-Identifier: Apache-2.0
//! `timer`: a length of time that somebody starts, and that says when it is
//! over.

use super::{
    Data, Done, Due, Form, Helper, Kind, Saved, Service, attributes, data, given, nothing, only,
};
use crate::value;
use crate::when::{Now, iso};
use serde_json::json;
use time::{Duration, OffsetDateTime, UtcOffset};

const IDLE: &str = "idle";
const ACTIVE: &str = "active";
const PAUSED: &str = "paused";

pub const KIND: Kind = Kind {
    domain: "timer",
    form: Form::Named {
        article: "a",
        settings: &["duration", "restore"],
        read: |block, found| {
            let before = found.problems.len();
            let duration = block.duration("duration", found);
            if duration.is_some_and(Duration::is_negative) {
                let line = block.get("duration").map_or(block.line, |(line, _)| line);
                found.tell(line, "`duration` cannot be less than nothing");
            }
            let settings = Settings {
                duration: whole_seconds(duration.unwrap_or_default()),
                restore: block.yes_or_no("restore", found).unwrap_or(false),
            };
            (found.problems.len() == before).then_some(super::Settings::Timer(settings))
        },
    },
    services: &[
        Service {
            name: "start",
            check: |data| length(data, "start"),
            answers: false,
        },
        Service {
            name: "change",
            check: |data| length(data, "change"),
            answers: false,
        },
        Service {
            name: "pause",
            check: nothing,
            answers: false,
        },
        Service {
            name: "cancel",
            check: nothing,
            answers: false,
        },
        Service {
            name: "finish",
            check: nothing,
            answers: false,
        },
    ],
};

/// A `duration` in seconds. Without one it is nothing, as in Home Assistant.
fn length(given_data: &Data, _service: &str) -> Result<Data, String> {
    only(given_data, &["duration"])?;
    let length = given(given_data, "duration", "a length of time", value::duration)?;
    let seconds = length.unwrap_or_default().as_seconds_f64();
    Ok(data([("duration", json!(seconds))]))
}

const fn whole_seconds(duration: Duration) -> Duration {
    Duration::seconds(duration.whole_seconds())
}

/// `1:05:00`: hours without a nought in front.
fn written(duration: Duration) -> String {
    // As Python divides: the rest is never negative.
    let seconds = duration.as_seconds_f64();
    let hours = (seconds / 3600.0).floor();
    let rest = hours.mul_add(-3600.0, seconds);
    let minutes = (rest / 60.0).floor();
    let seconds = minutes.mul_add(-60.0, rest).trunc();
    format!("{hours:.0}:{minutes:02.0}:{seconds:02.0}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    duration: Duration,
    /// Whether it goes on after a restart.
    restore: bool,
}

pub struct Timer {
    settings: Settings,
    state: &'static str,
    /// How long it has, or had when it was started.
    duration: Duration,
    remaining: Option<Duration>,
    end: Option<OffsetDateTime>,
    last_transition: Option<String>,
}

impl Timer {
    pub const fn new(settings: Settings) -> Self {
        Self {
            state: IDLE,
            duration: settings.duration,
            settings,
            remaining: None,
            end: None,
            last_transition: None,
        }
    }

    /// The state is written, and the home hears what has happened.
    fn says(&mut self, event: &'static str, data: Data) -> Done {
        let transition = event.split_once('.').map(|(_, transition)| transition);
        self.last_transition = transition.map(str::to_owned);
        Done {
            write: true,
            events: vec![(event, data)],
            ..Done::default()
        }
    }

    /// Start it with `duration`, or go on, or begin again.
    fn start(&mut self, duration: Duration, now: &Now) -> Done {
        let event = if self.state == IDLE {
            "timer.started"
        } else {
            "timer.restarted"
        };
        self.state = ACTIVE;
        let remaining = if duration.is_zero() {
            let left = self.remaining.filter(|left| !left.is_zero());
            left.unwrap_or(self.duration)
        } else {
            self.duration = duration;
            duration
        };
        self.remaining = Some(remaining);
        self.end = Some(later(now.second(), remaining));
        self.says(event, Data::new())
    }

    fn change_by(&mut self, duration: Duration, now: &Now) -> Result<Done, String> {
        let (ACTIVE, Some(end)) = (self.state, self.end) else {
            return Err("it is not running, and only then its time can be changed".to_owned());
        };
        let end = later(end, duration);
        let left = end - now.second();
        if let Some(remaining) = self.remaining.filter(|left| !left.is_zero()) {
            if left > self.duration {
                let longest = written(self.duration);
                return Err(format!(
                    "it cannot run longer than {longest}, which it was started with"
                ));
            }
            if (remaining + duration).is_negative() {
                return Err("it does not have as much time left".to_owned());
            }
        }
        self.end = Some(end);
        self.remaining = Some(left);
        // As in Home Assistant this is no transition.
        Ok(Done {
            write: true,
            events: vec![("timer.changed", Data::new())],
            ..Done::default()
        })
    }

    const fn reset(&mut self) {
        self.state = IDLE;
        self.end = None;
        self.remaining = None;
        self.duration = self.settings.duration;
    }

    fn finish(&mut self, now: &Now) -> Done {
        if self.state == IDLE {
            return Done::default();
        }
        let end = self.end.unwrap_or_else(|| now.second());
        self.reset();
        self.says("timer.finished", data([("finished_at", json!(iso(end)))]))
    }

    /// Go on as `saved`. `None` if that makes no sense.
    fn go_on(&mut self, saved: &Saved, now: &Now) -> Option<Done> {
        let attribute = |name| saved.attributes.get(name);
        let last = attribute("last_transition").and_then(|last| last.as_str());
        let last = last.map(str::to_owned);
        if saved.state == IDLE {
            self.last_transition = last;
            return Some(Done::written());
        }
        let duration = value::duration(attribute("duration")?)?;
        if saved.state == PAUSED {
            self.remaining = Some(value::duration(attribute("remaining")?)?);
            self.state = PAUSED;
            self.duration = duration;
            self.last_transition = last;
            return Some(Done::written());
        }
        let (end, offset) = value::date_time(attribute("finishes_at")?.as_str()?)?;
        let end = end.assume_offset(offset.unwrap_or(UtcOffset::UTC));
        self.duration = duration;
        let left = end - now.second();
        self.end = Some(end);
        self.state = ACTIVE;
        Some(if left.is_positive() {
            self.remaining = Some(left);
            self.start(Duration::ZERO, now)
        } else {
            // It was over while nobody could say so.
            self.finish(now)
        })
    }
}

/// `moment`, `duration` later; no later than the last day there is.
const fn later(moment: OffsetDateTime, duration: Duration) -> OffsetDateTime {
    moment.saturating_add(duration)
}

impl Helper for Timer {
    fn shown(&self) -> Saved {
        let mut attributes = attributes([
            ("duration", json!(written(self.duration))),
            ("last_transition", json!(self.last_transition)),
        ]);
        let mut add = |name: &str, value| attributes.insert(name.to_owned(), value);
        if let Some(end) = self.end {
            add("finishes_at", json!(iso(end)));
        }
        if let Some(remaining) = self.remaining {
            add("remaining", json!(written(remaining)));
        }
        if self.settings.restore {
            add("restore", json!(true));
        }
        Saved {
            state: self.state.to_owned(),
            attributes,
        }
    }

    fn begin(&mut self, saved: Option<&Saved>, now: &Now) -> Done {
        let saved = saved.filter(|_| self.settings.restore);
        saved
            .and_then(|saved| self.go_on(saved, now))
            .unwrap_or_else(Done::written)
    }

    fn change(&mut self, settings: &super::Settings, _now: &Now) -> Done {
        if let super::Settings::Timer(settings) = settings {
            self.settings = settings.clone();
        }
        if self.state == IDLE {
            self.duration = self.settings.duration;
        }
        Done::written()
    }

    fn serve(&mut self, service: &str, data: &Data, now: &Now) -> Result<Done, String> {
        let length = data.get("duration").and_then(value::duration);
        let length = length.unwrap_or_default();
        Ok(match service {
            "start" => self.start(length, now),
            "change" => return self.change_by(length, now),
            "pause" => {
                let (ACTIVE, Some(end)) = (self.state, self.end.take()) else {
                    return Ok(Done::default());
                };
                self.remaining = Some(end - now.second());
                self.state = PAUSED;
                self.says("timer.paused", Data::new())
            }
            "cancel" => {
                if self.state == IDLE {
                    return Ok(Done::default());
                }
                self.reset();
                self.says("timer.cancelled", Data::new())
            }
            _ => self.finish(now),
        })
    }

    fn due(&self) -> Option<Due> {
        self.end.map(Due::After)
    }

    fn ring(&mut self, now: &Now) -> Done {
        self.finish(now)
    }
}

#[cfg(test)]
mod tests {
    use super::written;
    use time::Duration;

    /// Compared with `_format_timedelta` of Home Assistant on 2026-12-23.
    #[test]
    fn a_length_of_time_is_written_as_there() {
        for (seconds, text) in [
            (0.0, "0:00:00"),
            (65.9, "0:01:05"),
            (360_000.0, "100:00:00"),
            (-60.0, "-1:59:00"),
        ] {
            assert_eq!(written(Duration::seconds_f64(seconds)), text);
        }
    }
}
