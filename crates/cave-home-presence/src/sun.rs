// SPDX-License-Identifier: Apache-2.0
//! `sun.sun`: where the sun stands, and what it does next
//! (`components/sun/entity.py`, release 2026.5.2).
//!
//! The sun moves all the time, and a home does not have to hear of it every
//! second. Home Assistant looks at it at every event of the day, and in between
//! the more often the more the light changes: every two minutes while it is
//! low, every twenty in the night. So does this.

use crate::view::View;
use cave_home_automation::place::Place;
use cave_home_automation::sun::{HORIZON, Light, SunEvent, next, position};
use time::macros::format_description;
use time::{Duration, OffsetDateTime, UtcOffset};

/// The light of a part of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Night,
    AstronomicalTwilight,
    NauticalTwilight,
    Twilight,
    /// Less than 10 degrees above the horizon.
    SmallDay,
    Day,
}

impl Phase {
    /// How often to look. The sun turns by a degree in four minutes.
    const fn pause(self) -> Duration {
        Duration::minutes(match self {
            Self::Night => 20,
            Self::AstronomicalTwilight => 8,
            Self::NauticalTwilight | Self::Day => 4,
            Self::Twilight | Self::SmallDay => 2,
        })
    }

    fn at(elevation: f64) -> Self {
        match elevation {
            e if e >= 10.0 => Self::Day,
            e if e >= 0.0 => Self::SmallDay,
            e if e >= -6.0 => Self::Twilight,
            e if e >= -12.0 => Self::NauticalTwilight,
            e if e >= -18.0 => Self::AstronomicalTwilight,
            _ => Self::Night,
        }
    }
}

/// The events of a day, each with the phase in front of it. Noon and midnight
/// come in the middle of one, near the poles of any.
const EVENTS: [(SunEvent, Option<Phase>); 12] = [
    (SunEvent::Dawn(Light::Astronomical), Some(Phase::Night)),
    (
        SunEvent::Dawn(Light::Nautical),
        Some(Phase::AstronomicalTwilight),
    ),
    (SunEvent::Dawn(Light::Civil), Some(Phase::NauticalTwilight)),
    (SunEvent::Sunrise, Some(Phase::Twilight)),
    (SunEvent::Dawn(Light::Day), Some(Phase::SmallDay)),
    (SunEvent::Noon, None),
    (SunEvent::Dusk(Light::Day), Some(Phase::Day)),
    (SunEvent::Sunset, Some(Phase::SmallDay)),
    (SunEvent::Dusk(Light::Civil), Some(Phase::Twilight)),
    (
        SunEvent::Dusk(Light::Nautical),
        Some(Phase::NauticalTwilight),
    ),
    (
        SunEvent::Dusk(Light::Astronomical),
        Some(Phase::AstronomicalTwilight),
    ),
    (SunEvent::Midnight, None),
];

/// The events that are attributes.
const SHOWN: [(&str, SunEvent); 6] = [
    ("next_dawn", SunEvent::Dawn(Light::Civil)),
    ("next_dusk", SunEvent::Dusk(Light::Civil)),
    ("next_midnight", SunEvent::Midnight),
    ("next_noon", SunEvent::Noon),
    ("next_rising", SunEvent::Sunrise),
    ("next_setting", SunEvent::Sunset),
];

/// The sun over a home, as somebody saw it who looked last.
pub struct Sun {
    place: Place,
    /// When somebody looked last at the clock.
    looked: OffsetDateTime,
    phase: Phase,
    /// The events of [`EVENTS`] that come next. Near the pole there may be none
    /// of a kind for a year.
    events: [Option<OffsetDateTime>; EVENTS.len()],
    /// The first of them.
    next_event: OffsetDateTime,
    /// When to look at the position again before that.
    next_position: Option<OffsetDateTime>,
    elevation: f64,
    azimuth: f64,
}

impl Sun {
    pub fn new(place: Place, now: OffsetDateTime) -> Self {
        let mut sun = Self {
            place,
            looked: now,
            phase: Phase::Night,
            events: [None; EVENTS.len()],
            next_event: now,
            next_position: None,
            elevation: 0.0,
            azimuth: 0.0,
        };
        sun.see_events(now);
        sun
    }

    /// Look at the sun if it is time to. Returns whether there is something
    /// new.
    pub fn look(&mut self, now: OffsetDateTime) -> bool {
        // Somebody has set the clock back, and other events come next.
        let is_earlier = now < self.looked - Duration::SECOND;
        self.looked = now;
        if is_earlier || now >= self.next_event {
            self.see_events(now);
        } else if self.next_position.is_some_and(|next| now >= next) {
            self.see_position(now);
        } else {
            return false;
        }
        true
    }

    /// When it is time to look again.
    pub fn next_look(&self) -> OffsetDateTime {
        self.next_position.unwrap_or(self.next_event)
    }

    fn see_events(&mut self, now: OffsetDateTime) {
        self.events = EVENTS.map(|(event, _)| next(event, now, &self.place));
        let first = self
            .events
            .iter()
            .zip(EVENTS)
            .filter_map(|(moment, (_, phase))| Some(((*moment)?, phase)))
            .min_by_key(|(moment, _)| *moment);
        // There is a noon every day.
        let (next_event, phase) = first.unwrap_or((now + Duration::DAY, None));
        self.next_event = next_event;
        self.phase =
            phase.unwrap_or_else(|| Phase::at(position(next_event, &self.place).elevation));
        self.see_position(now);
    }

    fn see_position(&mut self, now: OffsetDateTime) {
        let position = position(now, &self.place);
        let rounded = |degrees: f64| (degrees * 100.0).round() / 100.0;
        self.elevation = rounded(position.elevation);
        self.azimuth = rounded(position.azimuth);
        let pause = self.phase.pause();
        // Shortly before the next event it is not worth it.
        let is_close = now + pause * 1.25 > self.next_event;
        self.next_position = (!is_close).then(|| now + pause);
    }

    fn event(&self, event: SunEvent) -> Option<OffsetDateTime> {
        let mut events = self.events.iter().zip(EVENTS);
        events.find(|(_, (other, _))| *other == event)?.0.to_owned()
    }

    pub fn view(&self) -> View {
        let state = if self.elevation > HORIZON {
            "above_horizon"
        } else {
            "below_horizon"
        };
        let is_rising = self.event(SunEvent::Noon) < self.event(SunEvent::Midnight);
        let mut view = View::new(state)
            .with("elevation", self.elevation)
            .with("azimuth", self.azimuth)
            .with("rising", is_rising);
        for (name, event) in SHOWN {
            view = view.with_some(name, self.event(event).and_then(written));
        }
        view
    }
}

/// `moment` as Python writes it (`datetime.isoformat`), which is what the
/// templates of a household expect.
fn written(moment: OffsetDateTime) -> Option<String> {
    let moment = moment.to_offset(UtcOffset::UTC);
    let text = if moment.microsecond() == 0 {
        moment.format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second]+00:00"
        ))
    } else {
        moment.format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:6]+00:00"
        ))
    };
    text.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, Value, json};
    use time::format_description::well_known::Rfc3339;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// `sun.json` is what the `Sun` of Home Assistant has written into its home on a
    /// day in several places, also beyond the polar circle: when, whether it is
    /// above the horizon, its elevation and azimuth, whether it is on its way up,
    /// and what comes next, if that is new.
    #[test]
    fn a_day_goes_as_in_home_assistant() -> TestResult {
        let days = crate::compared::answers(include_str!("../tests/compared/sun.json"))?;
        let mut lines = 0;
        for (name, day) in days.as_object().ok_or("no days")? {
            let place = &day["case"];
            let number = |name: &str| place[name].as_f64().ok_or("no number");
            let place_here =
                Place::new(number("latitude")?, number("longitude")?, number("height")?)?;
            let date = place["date"].as_str().ok_or("no date")?;
            let begin = format!("{date}T00:00:00Z");
            let begin = OffsetDateTime::parse(&begin, &Rfc3339)?;
            let mut sun: Option<Sun> = None;
            let mut ahead = Map::new();
            for line in day["shown"].as_array().ok_or("nothing shown")? {
                let number = |part: usize| line[part].as_f64().ok_or("no number");
                let moment = begin + Duration::seconds_f64(number(0)?);
                if let Some(sun) = &mut sun {
                    let next = sun.next_look();
                    assert!(
                        (next - moment).abs() <= Duration::SECOND,
                        "{name}, {line}: {next}"
                    );
                    assert!(!sun.look(next - Duration::SECOND), "{name}, {line}");
                    assert!(sun.look(next), "{name}, {line}");
                }
                let seen = sun.get_or_insert_with(|| Sun::new(place_here, moment));
                assert!(
                    (seen.elevation - number(2)?).abs() < 0.015,
                    "{name}, {line}"
                );
                assert!((seen.azimuth - number(3)?).abs() < 0.015, "{name}, {line}");
                let view = seen.view();
                let is_above = view.state == "above_horizon";
                assert_eq!(json!(is_above), line[1], "{name}, {line}");
                assert_eq!(view.attributes["rising"], line[4], "{name}, {line}");
                ahead.extend(line[5].as_object().cloned().into_iter().flatten());
                for (what, there) in &ahead {
                    let read = |value: Option<&Value>| {
                        let text = value.and_then(Value::as_str).ok_or("no moment")?;
                        Ok::<_, Box<dyn std::error::Error>>(OffsetDateTime::parse(text, &Rfc3339)?)
                    };
                    let (ours, there) = (read(view.attributes.get(what))?, read(Some(there))?);
                    let off = (ours - there).abs();
                    assert!(off < Duration::SECOND, "{name}, {line}, {what}: {ours}");
                }
                lines += 1;
            }
        }
        assert!(lines > 2500, "{lines}");
        Ok(())
    }
}
