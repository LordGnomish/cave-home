// SPDX-License-Identifier: Apache-2.0
//! Which group is asked for its value, and when.
//!
//! A bus carries some twenty to forty telegrams a second for the whole house, so
//! two questions wait for their answers at a time, as in xknx
//! (`xknx/core/state_updater.py`, MIT), and what people want goes in between.

use crate::GroupAddress;
use crate::installation::Sync;
use std::time::Duration;
use tokio::time::Instant;

/// How many questions wait for an answer at the same time.
const AT_ONCE: usize = 2;

/// All groups that are asked.
#[derive(Debug)]
pub struct Asking {
    /// How long an answer may take.
    patience: Duration,
    groups: Vec<Group>,
    /// Those that have not answered. Whoever reads it empties it.
    pub silent: Vec<GroupAddress>,
}

#[derive(Debug)]
struct Group {
    address: GroupAddress,
    sync: Sync,
    /// When it is asked by the clock.
    next: Option<Instant>,
    /// When it is asked if it says nothing until then.
    check: Option<Instant>,
    question: Question,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    None,
    /// It is on its way to the bus.
    Under,
    /// It was on the bus, and the answer has time until then.
    Asked(Instant),
}

impl Group {
    fn next(&self) -> Option<Instant> {
        [self.next, self.check].into_iter().flatten().min()
    }

    /// There was an answer, or there is none: go on by the clock.
    fn rest(&mut self, is_answered: bool, now: Instant) {
        self.next = match self.sync {
            Sync::Never | Sync::Once => None,
            Sync::Expire(time) => Some(now + time),
            // Whether it said it by itself does not matter to the clock.
            Sync::Every(time) => match self.next {
                Some(next) if is_answered && next > now => Some(next),
                _ => Some(now + time),
            },
        };
        // Without an answer whoever wanted to look after it still does.
        if is_answered {
            self.check = None;
        }
        self.question = Question::None;
    }
}

impl Asking {
    pub const fn new(patience: Duration) -> Self {
        Self {
            patience,
            groups: Vec::new(),
            silent: Vec::new(),
        }
    }

    fn group(&mut self, address: GroupAddress) -> Option<&mut Group> {
        let mut groups = self.groups.iter_mut();
        groups.find(|group| group.address.raw() == address.raw())
    }

    /// Ask `address` as `sync` says from the next connection on. If somebody
    /// else wants to know it as well, whoever wants it more often is asked for.
    pub fn add(&mut self, address: GroupAddress, sync: Sync) {
        /// How often: the time between two questions, or none at all.
        const fn time(sync: Sync) -> Duration {
            match sync {
                Sync::Never | Sync::Once => Duration::MAX,
                Sync::Expire(time) | Sync::Every(time) => time,
            }
        }
        if let Some(group) = self.group(address) {
            if group.sync == Sync::Never || time(sync) < time(group.sync) {
                group.sync = sync;
            }
            return;
        }
        self.groups.push(Group {
            address,
            sync,
            next: None,
            check: None,
            question: Question::None,
        });
    }

    /// There is a new connection: everything is asked.
    pub fn begin(&mut self, now: Instant) {
        for group in &mut self.groups {
            group.next = (group.sync != Sync::Never).then_some(now);
            group.check = None;
            group.question = Question::None;
        }
    }

    /// The connection is gone.
    pub fn end(&mut self) {
        for group in &mut self.groups {
            group.next = None;
            group.check = None;
            group.question = Question::None;
        }
    }

    /// Somebody has told the value of `address`.
    pub fn heard(&mut self, address: GroupAddress, now: Instant) {
        if let Some(group) = self.group(address) {
            // One that has not been asked yet need not be.
            group.rest(true, now);
        }
    }

    /// Ask `address` at `moment`, unless it has said something until then.
    pub fn check(&mut self, address: GroupAddress, moment: Instant) {
        if let Some(group) = self.group(address) {
            if group.sync != Sync::Never {
                group.check = Some(moment);
            }
        }
    }

    /// The question for `address` was on the bus.
    pub fn is_asked(&mut self, address: GroupAddress, now: Instant) {
        let until = now + self.patience;
        if let Some(group) = self.group(address) {
            if group.question == Question::Under {
                group.question = Question::Asked(until);
            }
        }
    }

    /// The question for `address` was not on the bus.
    pub fn is_not_asked(&mut self, address: GroupAddress, now: Instant) {
        if let Some(group) = self.group(address) {
            if group.question == Question::Under {
                group.rest(false, now);
                self.silent.push(address);
            }
        }
    }

    /// The groups to ask now.
    pub fn due(&mut self, now: Instant) -> Vec<GroupAddress> {
        for group in &mut self.groups {
            if matches!(group.question, Question::Asked(until) if until <= now) {
                group.rest(false, now);
                self.silent.push(group.address);
            }
        }
        let mut free = self.free();
        let mut waiting: Vec<(Instant, usize)> = Vec::new();
        for (place, group) in self.groups.iter().enumerate() {
            let next = group.next().filter(|next| *next <= now);
            if let Some(next) = next.filter(|_| group.question == Question::None) {
                waiting.push((next, place));
            }
        }
        waiting.sort_unstable();
        let mut asked = Vec::new();
        for (_, place) in waiting {
            if free == 0 {
                break;
            }
            free -= 1;
            let group = &mut self.groups[place];
            group.next = None;
            group.check = None;
            group.question = Question::Under;
            asked.push(group.address);
        }
        asked
    }

    /// How many questions more can wait for an answer.
    fn free(&self) -> usize {
        let open = self.groups.iter();
        let open = open.filter(|group| group.question != Question::None);
        AT_ONCE.saturating_sub(open.count())
    }

    /// When [`due`](Self::due) has something to do if nobody says anything
    /// until then.
    pub fn next_at(&self) -> Option<Instant> {
        let is_free = self.free() > 0;
        let times = self.groups.iter().filter_map(|group| match group.question {
            Question::Asked(until) => Some(until),
            Question::Under => None,
            Question::None => group.next().filter(|_| is_free),
        });
        times.min()
    }
}
