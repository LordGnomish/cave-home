// SPDX-License-Identifier: Apache-2.0
#[cfg(test)]
mod tests {
    use super::*;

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
        let one = watch.begins("e1", "door", &[PERSON]);
        assert_eq!(seen(&one), [("door", PERSON, true)]);
        assert_eq!(watch.begins("e2", "door", &[PERSON]), []);
        assert_eq!(watch.ends("e1"), []);
        assert!(watch.is_seen("door", PERSON));
        assert_eq!(seen(&watch.ends("e2")), [("door", PERSON, false)]);
        assert_eq!(watch.ends("e2"), [], "it is over once");
    }

    #[test]
    fn an_event_can_turn_out_to_be_about_a_car_as_well() {
        let mut watch = Watch::default();
        assert_eq!(watch.begins("e1", "yard", &[]), []);
        let more = watch.more_about("e1", &[PERSON]);
        assert_eq!(seen(&more), [("yard", PERSON, true)]);
        let more = watch.more_about("e1", &[PERSON, CAR]);
        assert_eq!(seen(&more), [("yard", CAR, true)]);
        assert_eq!(watch.more_about("unheard", &[CAR]), []);
        assert_eq!(
            seen(&watch.ends("e1")),
            [("yard", PERSON, false), ("yard", CAR, false)]
        );
    }

    #[test]
    fn each_camera_sees_for_itself() {
        let mut watch = Watch::default();
        watch.begins("e1", "yard", &[Sight::Motion]);
        let door = watch.begins("e2", "door", &[Sight::Motion]);
        assert_eq!(seen(&door), [("door", Sight::Motion, true)]);
        assert_eq!(seen(&watch.ends("e1")), [("yard", Sight::Motion, false)]);
        assert!(watch.is_seen("door", Sight::Motion));
        watch.forget();
        assert!(!watch.is_seen("door", Sight::Motion));
    }

    #[test]
    fn events_that_never_end_make_room_for_others() {
        let mut watch = Watch::default();
        watch.begins("first", "yard", &[CAR]);
        for number in 1..MOST {
            watch.begins(&number.to_string(), "door", &[PERSON]);
        }
        assert!(watch.is_seen("yard", CAR));
        let changes = watch.begins("one more", "door", &[PERSON]);
        assert_eq!(seen(&changes), [("yard", CAR, false)]);
        assert_eq!(watch.going.len(), MOST);
    }
}
