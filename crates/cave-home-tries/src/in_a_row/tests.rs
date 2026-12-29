// SPDX-License-Identifier: Apache-2.0
use super::{CodesInARow, LockRule};
use core::time::Duration;

#[test]
fn after_more_codes_than_can_be_counted_the_next_one_still_has_to_wait() {
    let minute = Duration::from_secs(60);
    let rule = LockRule {
        in_a_row: 5,
        pause: minute,
        count_for: minute * 15,
    };
    let mut codes = CodesInARow {
        codes: u32::MAX,
        last: Duration::ZERO,
    };
    assert!(codes.takes_one(minute, false, &rule));
    assert!(codes.has_had_enough(&rule));
    assert!(!codes.takes_one(minute, false, &rule));
}
