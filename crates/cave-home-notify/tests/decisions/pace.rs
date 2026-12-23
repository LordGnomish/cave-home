// SPDX-License-Identifier: Apache-2.0
//! How often somebody may do something.

use cave_home_notify::RateLimiter;

#[test]
fn each_has_a_pace_of_its_own() {
    let mut pace = RateLimiter::new(2, 5);
    assert!(pace.take("192.0.2.1", 0));
    assert!(pace.take("192.0.2.1", 0));
    assert!(!pace.take("192.0.2.1", 0));
    assert!(pace.take("192.0.2.2", 0));
}

#[test]
fn who_has_to_wait_is_told_how_long() {
    let mut pace = RateLimiter::new(1, 5);
    assert_eq!(pace.wait("192.0.2.1", 100), 0);
    assert!(pace.take("192.0.2.1", 100));
    assert_eq!(pace.wait("192.0.2.1", 100), 5);
    assert_eq!(pace.wait("192.0.2.1", 103), 2);
    assert_eq!(pace.wait("192.0.2.1", 105), 0);
    assert!(pace.take("192.0.2.1", 105));
}

/// A name that has not been heard of for a while is forgotten: there are as
/// many of them as there are addresses.
#[test]
fn who_has_waited_long_enough_is_forgotten() {
    let mut pace = RateLimiter::new(2, 5);
    assert!(pace.take("192.0.2.1", 0));
    assert!(pace.take("192.0.2.2", 0));
    assert!(pace.take("192.0.2.2", 0));
    pace.forget_rested(5);
    assert_eq!(pace.known(), 1);
    pace.forget_rested(10);
    assert_eq!(pace.known(), 0);
}
