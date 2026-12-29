// SPDX-License-Identifier: Apache-2.0
//! Pauses that get longer.

use crate::TestResult;
use crate::drawn::Drawn;
use cave_home_tries::{Backoff, pause_after};
use std::time::Duration;

/// So many pauses one after the other: more than it takes from the shortest one
/// that there is to the longest.
const PAUSES: u32 = 140;

/// What becomes of a time in whole milliseconds.
fn in_millis(time: Duration) -> Result<u64, Box<dyn std::error::Error>> {
    // Longer than 500 million years is as long as that.
    Ok(u64::try_from(time.as_millis().min(u128::from(u64::MAX)))?)
}

/// What [`Backoff::next_delay`] promises, for one `first` and one `longest`.
fn keeps_its_promise(first: Duration, longest: Duration) -> TestResult {
    let what = format!("first {first:?}, longest {longest:?}");
    let mut pauses = Backoff::new(first, longest);
    let after = |number| pause_after(number, first, longest);
    let [first, longest] = [in_millis(first)?, in_millis(longest)?];
    let mut before = None;
    for number in 0..PAUSES {
        let pause = in_millis(pauses.next_delay())?;
        assert_eq!(in_millis(after(number))?, pause, "{what}, after {number}");
        assert!(pause <= longest, "{what}: {pause} is longer");
        let wanted = before.map_or(first, |before: u64| before.saturating_mul(2));
        assert_eq!(pause, wanted.min(longest), "{what}, after {before:?}");
        assert!(
            before.is_none_or(|before| before <= pause),
            "{what}: shorter"
        );
        before = Some(pause);
    }
    // The longest one is reached, unless there is no first one to begin with.
    assert_eq!(before, Some(if first == 0 { 0 } else { longest }), "{what}");
    assert_eq!(in_millis(after(u32::MAX))?, before.unwrap_or(0), "{what}");
    pauses.reset();
    assert_eq!(
        in_millis(pauses.next_delay())?,
        first.min(longest),
        "{what}"
    );
    Ok(())
}

/// Each pause up to 64 milliseconds as the first and as the longest one, and the
/// ends of what a time can be.
#[test]
fn each_pause_is_twice_as_long_and_none_longer_than_the_longest() -> TestResult {
    for first in 0..=64 {
        for longest in 0..=64 {
            keeps_its_promise(Duration::from_millis(first), Duration::from_millis(longest))?;
        }
    }
    let ends = [
        Duration::ZERO,
        Duration::from_nanos(1),
        Duration::from_nanos(999_999),
        Duration::from_nanos(1_999_999),
        Duration::from_millis(1),
        Duration::from_secs(1),
        Duration::from_secs(60),
        Duration::from_millis(u64::MAX / 2),
        Duration::from_millis(u64::MAX / 2 + 1),
        Duration::from_millis(u64::MAX),
        Duration::MAX,
    ];
    for first in ends {
        for longest in ends {
            keeps_its_promise(first, longest)?;
        }
    }
    Ok(())
}

#[test]
fn any_two_times_keep_it_as_well() -> TestResult {
    let mut drawn = Drawn::new(3);
    for _ in 0..20_000 {
        // Short ones as often as long ones.
        let [first, longest] = [(); 2].map(|()| {
            let bits = u32::try_from(drawn.below(64)).unwrap_or(0);
            Duration::from_nanos(drawn.number() >> bits)
        });
        keeps_its_promise(first, longest)?;
    }
    Ok(())
}

/// Those of the parts of a home that wait for a device.
#[test]
fn a_minute_is_reached_after_six_pauses() {
    let mut pauses = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
    let seconds = [(); 8].map(|()| pauses.next_delay().as_secs());
    assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 60, 60]);
}
