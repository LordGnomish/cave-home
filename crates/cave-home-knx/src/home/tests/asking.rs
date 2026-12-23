// SPDX-License-Identifier: Apache-2.0
//! When which group is asked for its value.

use super::{minutes, ms};
use crate::GroupAddress;
use crate::home::asking::Asking;
use crate::installation::Sync;
use tokio::time::Instant;

struct Talk {
    asking: Asking,
    now: Instant,
}

impl Talk {
    /// A connection to a house with groups that are asked as `syncs` say.
    fn begin(syncs: &[Sync]) -> Self {
        let mut asking = Asking::new(ms(2_000));
        for (number, sync) in (1..).zip(syncs) {
            asking.add(GroupAddress::from_raw(number), *sync);
        }
        let now = Instant::now();
        asking.begin(now);
        Self { asking, now }
    }

    /// The groups that are asked now. Each question is on the bus at once.
    fn asked(&mut self) -> Vec<u16> {
        let groups = self.asking.due(self.now);
        for group in &groups {
            self.asking.is_asked(*group, self.now);
        }
        groups.into_iter().map(GroupAddress::raw).collect()
    }

    fn hears(&mut self, number: u16) {
        self.asking.heard(GroupAddress::from_raw(number), self.now);
    }

    fn silent(&mut self) -> Vec<u16> {
        let silent = self.asking.silent.drain(..);
        silent.map(GroupAddress::raw).collect()
    }

    /// Turn the clock to the next moment something is due.
    fn goes_on(&mut self) -> Option<std::time::Duration> {
        let next = self.asking.next_at()?;
        let waited = next - self.now;
        self.now = next.max(self.now);
        Some(waited)
    }
}

/// Two at a time, the next one when one has answered, in the order of the
/// file.
#[test]
fn two_questions_at_a_time() {
    let mut talk = Talk::begin(&[Sync::Once; 5]);
    assert_eq!(talk.asked(), [1, 2]);
    assert_eq!(talk.asked(), [0; 0]);
    talk.hears(2);
    assert_eq!(talk.asked(), [3]);
    // One that is not asked can tell its value by itself.
    talk.hears(4);
    assert_eq!(talk.asked(), [0; 0]);
    talk.hears(1);
    assert_eq!(talk.asked(), [5]);
    talk.hears(3);
    talk.hears(5);
    assert_eq!(talk.goes_on(), None);
    assert_eq!(talk.silent(), [0; 0]);
}

/// The time for an answer begins when the question was on the bus.
#[test]
fn who_does_not_answer_makes_room_after_two_seconds() {
    let mut talk = Talk::begin(&[Sync::Once; 3]);
    let groups = talk.asking.due(talk.now);
    assert_eq!(groups.len(), 2);
    assert_eq!(talk.asking.next_at(), None);
    for group in groups {
        talk.asking.is_asked(group, talk.now);
    }
    assert_eq!(talk.goes_on(), Some(ms(2_000)));
    assert_eq!(talk.asking.due(talk.now), [GroupAddress::from_raw(3)]);
    assert_eq!(talk.silent(), [1, 2]);
    // A question that did not get to the bus has no answer either.
    talk.asking
        .is_not_asked(GroupAddress::from_raw(3), talk.now);
    assert_eq!(talk.silent(), [3]);
    assert_eq!(talk.goes_on(), None);
}

/// An hour after the last word, whoever said it.
#[test]
fn a_value_gets_old() {
    let mut talk = Talk::begin(&[Sync::DEFAULT]);
    assert_eq!(talk.asked(), [1]);
    talk.hears(1);
    talk.now += minutes(50);
    talk.hears(1);
    assert_eq!(talk.goes_on(), Some(minutes(60)));
    assert_eq!(talk.asked(), [1]);
    // Without an answer it is asked again in an hour.
    assert_eq!(talk.goes_on(), Some(ms(2_000)));
    assert_eq!(talk.asked(), [0; 0]);
    assert_eq!(talk.silent(), [1]);
    assert_eq!(talk.goes_on(), Some(minutes(60)));
    assert_eq!(talk.asked(), [1]);
}

/// Again and again, whatever is said in between.
#[test]
fn some_are_asked_by_the_clock() {
    let mut talk = Talk::begin(&[Sync::Every(minutes(30)), Sync::Never]);
    assert_eq!(talk.asked(), [1]);
    talk.hears(1);
    talk.now += minutes(20);
    talk.hears(1);
    assert_eq!(talk.goes_on(), Some(minutes(10)));
    assert_eq!(talk.asked(), [1]);
    talk.hears(1);
    assert_eq!(talk.goes_on(), Some(minutes(30)));
}

/// After a command a device is to say what it has done. If it does not, it is
/// asked.
#[test]
fn a_command_is_looked_after() {
    let mut talk = Talk::begin(&[Sync::DEFAULT, Sync::Never]);
    talk.asked();
    talk.hears(1);
    let one = GroupAddress::from_raw(1);
    talk.asking.check(one, talk.now + ms(1_000));
    talk.hears(1);
    assert_eq!(talk.goes_on(), Some(minutes(60)));
    talk.asked();
    talk.hears(1);
    talk.asking.check(one, talk.now + ms(1_000));
    assert_eq!(talk.goes_on(), Some(ms(1_000)));
    assert_eq!(talk.asked(), [1]);
    talk.hears(1);
    assert_eq!(talk.goes_on(), Some(minutes(60)));
    assert_eq!(talk.asked(), [1]);
    talk.hears(1);
    // One that is never to be asked is not asked then either.
    talk.asking.check(GroupAddress::from_raw(2), talk.now);
    assert_eq!(talk.asked(), [0; 0]);
}

/// A question from before the command has no answer. The one after it is asked
/// all the same.
#[test]
fn a_command_is_looked_after_while_a_question_waits() {
    let mut talk = Talk::begin(&[Sync::Once]);
    assert_eq!(talk.asked(), [1]);
    talk.asking
        .check(GroupAddress::from_raw(1), talk.now + ms(1_000));
    assert_eq!(talk.goes_on(), Some(ms(2_000)));
    assert_eq!(talk.asked(), [1]);
    talk.hears(1);
    assert_eq!(talk.goes_on(), None);
}

/// The same group for two things: it is asked once, for the one that wants it
/// more often.
#[test]
fn a_group_of_two_things_is_asked_once() {
    let mut talk = Talk::begin(&[Sync::Once]);
    let one = GroupAddress::from_raw(1);
    talk.asking.add(one, Sync::Never);
    talk.asking.add(one, Sync::Expire(minutes(60)));
    talk.asking.add(one, Sync::Every(minutes(20)));
    talk.asking.add(one, Sync::Expire(minutes(30)));
    talk.asking.begin(talk.now);
    assert_eq!(talk.asked(), [1]);
    talk.hears(1);
    assert_eq!(talk.goes_on(), Some(minutes(20)));
}

#[test]
fn a_new_connection_asks_everything_anew() {
    let mut talk = Talk::begin(&[Sync::Once, Sync::DEFAULT, Sync::Never]);
    talk.asked();
    talk.hears(1);
    talk.asking.end();
    assert_eq!(talk.goes_on(), None);
    assert_eq!(talk.asked(), [0; 0]);
    talk.asking.begin(talk.now);
    assert_eq!(talk.asked(), [1, 2]);
}
