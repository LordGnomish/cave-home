// SPDX-License-Identifier: Apache-2.0

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Not everybody at the same time.
    #[test]
    fn homes_are_spread() {
        let pauses: std::collections::BTreeSet<Duration> = (0..200).map(|_| some(SPREAD)).collect();
        assert!(pauses.len() > 50, "{}", pauses.len());
        assert!(pauses.iter().all(|pause| *pause < SPREAD));
        assert!(at_the_start() < 2 * MINUTE);
    }
}
