// SPDX-License-Identifier: Apache-2.0
//! Lamps with a dimmer for each color: the home hears of a color when it is
//! complete.

use super::ms;
use crate::home::light::Lamp;
use crate::home::thing::Thing;
use crate::installation::{Colors, Dimmer, Groups, Light};
use crate::telegram::{GroupTelegram, Payload};
use crate::{GroupAddress, GroupService, IndividualAddress};
use tokio::time::Instant;

const RED: u16 = 1;
const GREEN: u16 = 2;
const BLUE: u16 = 3;

fn lamp() -> Lamp {
    let dimmer = |group| Dimmer {
        brightness: Groups(vec![GroupAddress::from_raw(group)]),
        ..Dimmer::default()
    };
    Lamp::new(Light {
        colors: Some(Colors::Each([RED, GREEN, BLUE].map(dimmer).into())),
        ..Light::default()
    })
}

/// Whether the home hears of it at once if `group` is told `value`.
fn is_told(lamp: &mut Lamp, group: u16, value: u8, now: Instant) -> bool {
    let telegram = GroupTelegram {
        source: IndividualAddress::from_raw(0x1101),
        destination: GroupAddress::from_raw(group),
        service: GroupService::Write,
        payload: Payload::Bytes(vec![value]),
    };
    lamp.hear(&telegram, false, now).is_news
}

#[test]
fn three_dimmers_are_one_color() {
    let start = Instant::now();
    let mut lamp = lamp();
    assert_eq!(lamp.next_at(start), None);
    assert!(!is_told(&mut lamp, RED, 9, start));
    assert!(!is_told(&mut lamp, GREEN, 9, start + ms(10)));
    assert!(is_told(&mut lamp, BLUE, 9, start + ms(20)));
    assert_eq!(lamp.next_at(start), None);
    // Only one of them has changed.
    let later = start + ms(1000);
    assert!(!is_told(&mut lamp, RED, 7, later));
    assert!(!is_told(&mut lamp, RED, 8, later + ms(50)));
    assert_eq!(lamp.next_at(later), Some(later + ms(200)));
    assert_eq!(lamp.due(later + ms(200)), Vec::new());
    assert_eq!(lamp.next_at(later), None);
    assert_eq!(lamp.shown(later).1["brightness"], 9);
}
