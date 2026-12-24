// SPDX-License-Identifier: Apache-2.0
//! How often the weather service is asked.
//!
//! It says itself until when an answer holds (`Expires`), and in its
//! documentation how long a client waits at least: longer outside of the north,
//! where there is something new every six hours only
//! (<https://api.met.no/weatherapi/locationforecast/2.0/documentation>, "Update
//! intervals").

use cave_home_automation::place::Place;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc2822;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// The least time between two questions: in the north, where there is a new
/// forecast every hour, and everywhere else.
const NORTH: Duration = HOUR;
const WORLD: Duration = Duration::from_secs(3 * 60 * 60);

/// The most that is added to every pause, so that not all homes ask at the same
/// minute.
const SPREAD: Duration = Duration::from_secs(10 * 60);

/// The pause after the first question without an answer. Each one is twice as
/// long as the one before.
const FIRST: Duration = Duration::from_secs(5 * 60);
const LONGEST: Duration = Duration::from_secs(6 * 60 * 60);

/// The pause when the service asks for one and does not say how long.
const ASKED_FOR: Duration = Duration::from_secs(30 * 60);

/// The pause between two questions about warnings, as in Home Assistant
/// (`DEFAULT_SCAN_INTERVAL`), and the longest one without an answer.
pub const WARNINGS: Duration = Duration::from_secs(15 * 60);

/// The times that an answer names, as they are written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    pub date: Option<String>,
    pub expires: Option<String>,
}

/// The least time between two questions about `place`.
fn least(place: &Place) -> Duration {
    // Well inside of what the service calls the Nordic region. Somebody at its
    // edge gets a new forecast some hours later.
    let is_north =
        (55.0..=72.0).contains(&place.latitude()) && (4.0..=31.5).contains(&place.longitude());
    if is_north { NORTH } else { WORLD }
}

/// Some time up to `most`, another one each time.
fn some(most: Duration) -> Duration {
    // Each of these begins with other random numbers.
    let number = RandomState::new().build_hasher().finish() % 1000;
    most.mul_f64(f64::from(u32::try_from(number).unwrap_or(0)) / 1000.0)
}

/// How long an answer holds, by what it says itself.
fn holds(named: &Named) -> Duration {
    let read = |text: &Option<String>| {
        let text = text.as_deref()?;
        OffsetDateTime::parse(text, &Rfc2822).ok()
    };
    // Both are times of the service, so it does not matter whether the clock of
    // the home is right.
    let holds = read(&named.expires).zip(read(&named.date));
    let holds = holds.and_then(|(expires, date)| Duration::try_from(expires - date).ok());
    holds.unwrap_or_default().min(DAY)
}

/// How long to wait after an answer about `place`.
pub fn after_an_answer(named: &Named, place: &Place) -> Duration {
    holds(named).max(least(place)) + some(SPREAD)
}

/// How long to wait after so many answers without a forecast. The last of them
/// holds as well.
pub fn after_nothing(named: &Named, times: u32) -> Duration {
    let holds = holds(named);
    let silence = after_silence(times);
    if holds > silence {
        holds + some(SPREAD)
    } else {
        silence
    }
}

/// How long to wait after an answer about warnings.
pub fn after_warnings() -> Duration {
    WARNINGS.saturating_sub(some(MINUTE))
}

/// How long to wait when there was no answer for so many times.
pub fn after_silence(times: u32) -> Duration {
    let grown = 1_u32
        .checked_shl(times.saturating_sub(1))
        .unwrap_or(u32::MAX);
    let pause = FIRST.saturating_mul(grown).min(LONGEST);
    pause + some(pause / 10)
}

/// How long to wait when the service has said no.
pub fn after_a_no(is_for_good: bool, said: Option<Duration>) -> Duration {
    let least = if is_for_good { DAY } else { ASKED_FOR };
    said.unwrap_or_default().min(DAY).max(least) + some(SPREAD)
}

/// How long to wait at the start of a home that has a forecast, though it is
/// time for a new one. After a power cut a whole town starts at once.
pub fn at_the_start() -> Duration {
    some(2 * MINUTE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn after_an_answer_as_long_as_it_holds() -> TestResult {
        let oslo = Place::new(59.91, 10.75, 0.0)?;
        let istanbul = Place::new(41.01, 28.98, 0.0)?;
        let named = |expires: &str| Named {
            date: Some("Tue, 05 Jan 2027 09:00:00 GMT".to_owned()),
            expires: Some(expires.to_owned()),
        };
        for (expires, place, minutes) in [
            ("Tue, 05 Jan 2027 09:31:00 GMT", &oslo, 60),
            ("Tue, 05 Jan 2027 09:31:00 GMT", &istanbul, 180),
            ("Tue, 05 Jan 2027 14:00:00 GMT", &oslo, 300),
            ("Tue, 05 Jan 2027 08:00:00 GMT", &oslo, 60),
            ("Tue, 05 Jan 2038 09:00:00 GMT", &istanbul, 1440),
            ("0", &oslo, 60),
        ] {
            for _ in 0..50 {
                let pause = after_an_answer(&named(expires), place);
                let least = MINUTE * minutes;
                assert!(
                    (least..least + SPREAD).contains(&pause),
                    "{expires}: {pause:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn pauses_grow_and_end() {
        for (times, minutes) in [(1, 5), (2, 10), (3, 20), (7, 320), (8, 360), (90, 360)] {
            let (pause, least) = (after_silence(times), MINUTE * minutes);
            assert!(
                (least..=least + least / 10).contains(&pause),
                "{times}: {pause:?}"
            );
        }
        for (is_for_good, said, minutes) in [
            (false, None, 30),
            (false, Some(MINUTE), 30),
            (false, Some(2 * HOUR), 120),
            (false, Some(100 * DAY), 1440),
            (true, None, 1440),
        ] {
            let (pause, least) = (after_a_no(is_for_good, said), MINUTE * minutes);
            assert!(
                (least..least + SPREAD).contains(&pause),
                "{said:?}: {pause:?}"
            );
        }
    }

    /// Not everybody at the same time, whatever they wait for.
    #[test]
    fn homes_are_spread() -> TestResult {
        let oslo = Place::new(59.91, 10.75, 0.0)?;
        let pauses: [&dyn Fn() -> Duration; 4] = [
            &|| after_an_answer(&Named::default(), &oslo),
            &|| after_silence(1),
            &|| after_a_no(false, None),
            &at_the_start,
        ];
        for (place, pause) in pauses.into_iter().enumerate() {
            let all: BTreeSet<Duration> = (0..200).map(|_| pause()).collect();
            assert!(all.len() > 50, "{place}: {}", all.len());
        }
        assert!(at_the_start() < 2 * MINUTE);
        Ok(())
    }
}
