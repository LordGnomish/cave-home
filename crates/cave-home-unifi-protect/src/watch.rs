// SPDX-License-Identifier: Apache-2.0
//! What the cameras see at the moment.
//!
//! A console says when something begins and when it ends, each time with the id
//! of the event. Several can go on at once at the same camera, and one event can
//! be about a person first and about a car as well a moment later. So a camera
//! sees a person for as long as any event with a person in it goes on. Home
//! Assistant 2026.5.2 decides it the same way
//! (`ProtectEventBinarySensor`, `components/unifiprotect/binary_sensor.py`, with
//! `uiprotect` 10.4.1, MIT).

use crate::detect::SmartDetectType;
use std::collections::VecDeque;
use std::time::Duration;

/// How many events can go on at a time. When there are more, the end of the
/// oldest one was missed.
const MOST: usize = 256;

/// How long an event can go on. After that its end was missed
/// (`EVENTS_ACTIVE_TTL` of `uiprotect`).
const LONGEST: Duration = Duration::from_secs(30 * 60);

/// What a camera can see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sight {
    /// Something moves.
    Motion,
    /// It has recognised what it is.
    Known(SmartDetectType),
}

/// Something has begun or ended at a camera.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub camera: String,
    pub sight: Sight,
    /// Whether the camera sees it now.
    pub is_seen: bool,
}

/// An event that goes on.
#[derive(Debug, Clone)]
struct Going {
    id: String,
    camera: String,
    sights: Vec<Sight>,
    /// When it has begun.
    since: Duration,
}

/// Everything that goes on at all cameras. It has no clock: `now` is how long
/// it is since any moment that stays the same.
#[derive(Debug, Clone, Default)]
pub struct Watch {
    /// The oldest first.
    going: VecDeque<Going>,
}

impl Watch {
    /// Whether `camera` sees this at the moment.
    #[must_use]
    pub fn is_seen(&self, camera: &str, sight: Sight) -> bool {
        let mut going = self.going.iter();
        going.any(|event| event.camera == camera && event.sights.contains(&sight))
    }

    /// The event `id` has begun at `camera`, or there is more in it than was
    /// known. Returns what the camera sees now and has not seen before.
    pub fn begins(
        &mut self,
        id: &str,
        camera: &str,
        sights: &[Sight],
        now: Duration,
    ) -> Vec<Change> {
        let place = self.going.iter().position(|event| event.id == id);
        let mut changes = Vec::new();
        if place.is_none() && self.going.len() >= MOST {
            if let Some(oldest) = self.going.front().map(|event| event.id.clone()) {
                changes = self.ends(&oldest);
            }
        }
        let new = sights.iter().filter(|sight| !self.is_seen(camera, **sight));
        changes.extend(new.map(|sight| Change {
            camera: camera.to_owned(),
            sight: *sight,
            is_seen: true,
        }));
        if let Some(event) = place.and_then(|place| self.going.get_mut(place)) {
            for sight in sights {
                if !event.sights.contains(sight) {
                    event.sights.push(*sight);
                }
            }
        } else {
            self.going.push_back(Going {
                id: id.to_owned(),
                camera: camera.to_owned(),
                sights: sights.to_vec(),
                since: now,
            });
        }
        changes
    }

    /// More is known about the event `id`, which has begun before. Nothing is
    /// returned for one that nobody has heard of.
    pub fn more_about(&mut self, id: &str, sights: &[Sight], now: Duration) -> Vec<Change> {
        let camera = self.camera_of(id).map(str::to_owned);
        camera.map_or_else(Vec::new, |camera| self.begins(id, &camera, sights, now))
    }

    /// The camera of the event `id`, if that goes on.
    #[must_use]
    pub fn camera_of(&self, id: &str) -> Option<&str> {
        let event = self.going.iter().find(|event| event.id == id)?;
        Some(&event.camera)
    }

    /// The event `id` is over. Returns what its camera does not see any more.
    pub fn ends(&mut self, id: &str) -> Vec<Change> {
        let place = self.going.iter().position(|event| event.id == id);
        let Some(event) = place.and_then(|place| self.going.remove(place)) else {
            return Vec::new();
        };
        let over = event.sights.into_iter();
        over.filter(|sight| !self.is_seen(&event.camera, *sight))
            .map(|sight| Change {
                camera: event.camera.clone(),
                sight,
                is_seen: false,
            })
            .collect()
    }

    /// When the oldest event has gone on for too long.
    #[must_use]
    pub fn next_end(&self) -> Option<Duration> {
        let oldest = self.going.front()?;
        Some(oldest.since.saturating_add(LONGEST))
    }

    /// Whatever has gone on for too long is over. Returns what no camera sees
    /// any more.
    pub fn ends_by(&mut self, now: Duration) -> Vec<Change> {
        let mut changes = Vec::new();
        while let Some(oldest) = self.going.front() {
            if oldest.since.saturating_add(LONGEST) > now {
                break;
            }
            let id = oldest.id.clone();
            changes.extend(self.ends(&id));
        }
        changes
    }

    /// Nobody has listened for a while: what went on then may be over.
    pub fn forget(&mut self) {
        self.going.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Duration = Duration::ZERO;
    const PERSON: Sight = Sight::Known(SmartDetectType::Person);
    const CAR: Sight = Sight::Known(SmartDetectType::Vehicle);

    fn seen(changes: &[Change]) -> Vec<(&str, Sight, bool)> {
        let changes = changes.iter();
        changes
            .map(|change| (change.camera.as_str(), change.sight, change.is_seen))
            .collect()
    }

    #[test]
    fn a_person_is_seen_until_the_last_event_with_one_is_over() {
        let mut watch = Watch::default();
        let one = watch.begins("e1", "door", &[PERSON], NOW);
        assert_eq!(seen(&one), [("door", PERSON, true)]);
        assert_eq!(watch.begins("e2", "door", &[PERSON], NOW), []);
        assert_eq!(watch.ends("e1"), []);
        assert!(watch.is_seen("door", PERSON));
        assert_eq!(seen(&watch.ends("e2")), [("door", PERSON, false)]);
        assert_eq!(watch.ends("e2"), [], "it is over once");
    }

    #[test]
    fn an_event_can_turn_out_to_be_about_a_car_as_well() {
        let mut watch = Watch::default();
        assert_eq!(watch.begins("e1", "yard", &[], NOW), []);
        let more = watch.more_about("e1", &[PERSON], NOW);
        assert_eq!(seen(&more), [("yard", PERSON, true)]);
        let more = watch.more_about("e1", &[PERSON, CAR], NOW);
        assert_eq!(seen(&more), [("yard", CAR, true)]);
        assert_eq!(watch.more_about("unheard", &[CAR], NOW), []);
        assert_eq!(
            seen(&watch.ends("e1")),
            [("yard", PERSON, false), ("yard", CAR, false)]
        );
    }

    #[test]
    fn each_camera_sees_for_itself() {
        let mut watch = Watch::default();
        watch.begins("e1", "yard", &[Sight::Motion], NOW);
        let door = watch.begins("e2", "door", &[Sight::Motion], NOW);
        assert_eq!(seen(&door), [("door", Sight::Motion, true)]);
        assert_eq!(seen(&watch.ends("e1")), [("yard", Sight::Motion, false)]);
        assert!(watch.is_seen("door", Sight::Motion));
        watch.forget();
        assert!(!watch.is_seen("door", Sight::Motion));
    }

    /// The console has not said that it is over, or nobody has heard it.
    #[test]
    fn what_never_ends_is_over_after_half_an_hour() {
        let mut watch = Watch::default();
        let minutes = |minutes: u64| Duration::from_secs(60 * minutes);
        assert_eq!(watch.next_end(), None);
        watch.begins("e1", "yard", &[CAR], minutes(1));
        watch.begins("e2", "door", &[PERSON], minutes(5));
        // To know more about it does not make it younger.
        watch.more_about("e1", &[PERSON], minutes(20));
        assert_eq!(watch.next_end(), Some(minutes(31)));
        assert_eq!(watch.ends_by(minutes(30)), []);
        assert_eq!(
            seen(&watch.ends_by(minutes(31))),
            [("yard", CAR, false), ("yard", PERSON, false)]
        );
        assert_eq!(watch.next_end(), Some(minutes(35)));
        assert_eq!(seen(&watch.ends_by(minutes(99))), [("door", PERSON, false)]);
        assert_eq!(watch.next_end(), None);
    }

    #[test]
    fn events_that_never_end_make_room_for_others() {
        let mut watch = Watch::default();
        watch.begins("first", "yard", &[CAR], NOW);
        for number in 1..MOST {
            watch.begins(&number.to_string(), "door", &[PERSON], NOW);
        }
        assert!(watch.is_seen("yard", CAR));
        let changes = watch.begins("one more", "door", &[PERSON], NOW);
        assert_eq!(seen(&changes), [("yard", CAR, false)]);
        assert_eq!(watch.going.len(), MOST);
    }
}
