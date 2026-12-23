// SPDX-License-Identifier: Apache-2.0
//! Where a blind is while it moves. 0 is open and 100 closed, as on the bus.

use super::ms;
use crate::home::travel::{Direction, Travel};
use tokio::time::Instant;

/// Ten seconds down, twenty up.
fn blind() -> (Travel, Instant) {
    (Travel::new(ms(10_000), ms(20_000)), Instant::now())
}

#[test]
fn nobody_knows_at_first() {
    let (travel, now) = blind();
    assert_eq!(travel.position(now), None);
    assert_eq!(travel.moving(now), None);
    assert_eq!(travel.arrives_at(now), None);
}

/// From an unknown place it is taken to be where it was sent, at once.
#[test]
fn the_first_way_has_no_length() {
    let (mut travel, now) = blind();
    travel.go_to(100, now);
    assert_eq!(travel.position(now), Some(100));
    assert_eq!(travel.moving(now), None);
}

#[test]
fn it_is_where_the_time_says() {
    let (mut travel, now) = blind();
    travel.is_at(0, now);
    travel.go_to(100, now);
    assert_eq!(travel.moving(now), Some(Direction::Down));
    assert_eq!(travel.arrives_at(now), Some(now + ms(10_000)));
    assert_eq!(travel.position(now + ms(2_550)), Some(25));
    assert_eq!(travel.position(now + ms(9_999)), Some(99));
    assert_eq!(travel.position(now + ms(10_000)), Some(100));
    assert_eq!(travel.moving(now + ms(10_000)), None);
    // And up from there, slower.
    let later = now + ms(60_000);
    travel.go_to(50, later);
    assert_eq!(travel.moving(later), Some(Direction::Up));
    assert_eq!(travel.position(later + ms(5_000)), Some(75));
    assert_eq!(travel.arrives_at(later), Some(later + ms(10_000)));
    assert_eq!(travel.position(later + ms(90_000)), Some(50));
}

#[test]
fn it_stops_and_turns_round_on_its_way() {
    let (mut travel, now) = blind();
    travel.is_at(0, now);
    travel.go_to(100, now);
    travel.stop(now + ms(3_000));
    assert_eq!(travel.position(now + ms(8_000)), Some(30));
    assert_eq!(travel.moving(now + ms(8_000)), None);
    assert_eq!(travel.last, Some(Direction::Down));
    travel.go_to(100, now + ms(10_000));
    travel.go_to(0, now + ms(12_000));
    assert_eq!(travel.moving(now + ms(12_000)), Some(Direction::Up));
    assert_eq!(travel.position(now + ms(12_000)), Some(50));
    assert_eq!(travel.position(now + ms(16_000)), Some(30));
}

/// What the blind tells counts more than the time.
#[test]
fn what_it_tells_corrects_the_time() {
    let (mut travel, now) = blind();
    travel.is_at(0, now);
    travel.go_to(100, now);
    travel.is_at(20, now + ms(5_000));
    assert_eq!(travel.position(now + ms(5_000)), Some(20));
    assert_eq!(travel.moving(now + ms(5_000)), Some(Direction::Down));
    assert_eq!(travel.arrives_at(now), Some(now + ms(13_000)));
    travel.is_at(100, now + ms(6_000));
    assert_eq!(travel.moving(now + ms(6_000)), None);
    // It stands, so this is where it stands.
    travel.is_at(35, now + ms(7_000));
    assert_eq!(travel.position(now + ms(99_000)), Some(35));
    assert_eq!(travel.moving(now + ms(7_000)), None);
}

#[test]
fn no_time_at_all_is_at_once() {
    let now = Instant::now();
    let mut travel = Travel::new(ms(0), ms(0));
    travel.is_at(0, now);
    travel.go_to(100, now);
    assert_eq!(travel.position(now), Some(100));
}
