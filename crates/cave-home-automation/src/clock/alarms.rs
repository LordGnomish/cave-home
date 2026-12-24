// SPDX-License-Identifier: Apache-2.0
//! Alarms: something happens whenever a clock shows certain times, or when the
//! sun rises or sets.
//!
//! All alarms of a clock share one timer, a task that sleeps until the first
//! of them is due.
//!
//! # A clock that is set
//!
//! Nobody tells a program that the clock of its computer has been set, or
//! that the computer has slept. So the timer sleeps for a minute at most, and
//! then compares what the clock shows with how long it has been running:
//!
//! - The clock has jumped forward: what was due in between is not made up
//!   for. Only what is not later than a minute rings all the same, because a
//!   time server puts a clock right by a second or two, and that must not
//!   cost a household its morning.
//! - It has been set back: an alarm that has rung does not ring for the same
//!   time again. One that has not is still to come.
//! - It has been set back by a day or more: what it showed until then was
//!   nonsense, and so nothing has rung yet.
//!
//! In Home Assistant, release 2026.5.2, each time has a timer of its own
//! (`_TrackUTCTimeChange` and `_TrackPointUTCTime`, `helpers/event.py`). When
//! the clock is set back it behaves in the same way, however far that is. It
//! does not notice that a clock is set forward: what is due then starts later
//! than it should, by as much as the clock was wrong.

use std::collections::BTreeMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use time::OffsetDateTime;
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tokio::task::AbortHandle;

use super::hands::Reading;
use super::moments::Moments;
use super::{Clock, Face};
use crate::error::{HassError, HassResult};

/// How long the timer does not look at the clock, and how late an alarm can
/// be behind a jump.
const LOOK: Duration = Duration::from_secs(60);

const SECOND: Duration = Duration::from_secs(1);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

type Ring = Arc<dyn Fn() + Send + Sync>;

/// The alarms of a clock and their timer, which ends when this is dropped.
pub(super) struct Alarms {
    shared: Arc<Shared>,
    /// It starts with the first alarm.
    timer: Mutex<Option<AbortHandle>>,
}

struct Shared {
    face: Face,
    set: Mutex<Set>,
    /// Told when there is a new alarm, which may be due before all others.
    changed: Notify,
}

#[derive(Default)]
struct Set {
    alarms: BTreeMap<u64, Entry>,
    /// The number of the next alarm.
    next: u64,
}

struct Entry {
    moments: Moments,
    due: Option<OffsetDateTime>,
    /// When it has rung last, by the clock.
    rang: Option<OffsetDateTime>,
    ring: Ring,
}

/// An alarm that is set, until this is dropped.
#[must_use = "an alarm that nobody holds is not set"]
pub struct Alarm {
    clock: Clock,
    number: u64,
}

impl fmt::Debug for Alarm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Alarm")
            .field("number", &self.number)
            .finish_non_exhaustive()
    }
}

impl Drop for Alarm {
    fn drop(&mut self) {
        let mut set = self.clock.0.alarms.shared.set.lock();
        let entry = set.alarms.remove(&self.number);
        // What it holds is not dropped under the lock.
        drop(set);
        drop(entry);
    }
}

impl Clock {
    /// Calls `ring` in every second in which one of `moments` is due, this
    /// second included.
    ///
    /// # Errors
    /// There is no Tokio runtime here for the timer.
    pub(crate) fn alarm(
        &self,
        moments: impl Into<Moments>,
        ring: impl Fn() + Send + Sync + 'static,
    ) -> HassResult<Alarm> {
        let (moments, alarms) = (moments.into(), &self.0.alarms);
        let runtime = Handle::try_current().map_err(|_| {
            HassError::msg("a rule by the clock can only be made in a Tokio runtime")
        })?;
        // One reading for the alarm and for a timer that starts with it: what
        // is due before the first turn of that task is due all the same.
        let now = alarms.shared.face.hands.read();
        let mut set = alarms.shared.set.lock();
        let number = set.next;
        set.next += 1;
        let entry = Entry {
            moments,
            due: moments.next(now.shown, &alarms.shared.face),
            rang: None,
            ring: Arc::new(ring),
        };
        set.alarms.insert(number, entry);
        drop(set);
        let mut keeper = alarms.timer.lock();
        if keeper.as_ref().is_none_or(AbortHandle::is_finished) {
            let task = runtime.spawn(keep(alarms.shared.clone(), now));
            *keeper = Some(task.abort_handle());
        } else {
            alarms.shared.changed.notify_one();
        }
        drop(keeper);
        Ok(Alarm {
            clock: self.clone(),
            number,
        })
    }
}

impl Alarms {
    pub fn new(face: Face) -> Self {
        Self {
            shared: Arc::new(Shared {
                face,
                set: Mutex::default(),
                changed: Notify::new(),
            }),
            timer: Mutex::default(),
        }
    }

    /// The clock stands somewhere else, where the sun rises at another time.
    pub fn has_moved(&self) {
        self.set_anew(|moments| matches!(moments, Moments::BySun(_)));
    }

    /// The clock goes by another time zone, in which it shows another time.
    pub fn has_another_zone(&self) {
        self.set_anew(|_| true);
    }

    /// Those with such moments are due at others from now on.
    fn set_anew(&self, is_concerned: impl Fn(&Moments) -> bool) {
        let now = self.shared.face.hands.read();
        for alarm in self.shared.set.lock().alarms.values_mut() {
            if is_concerned(&alarm.moments) {
                alarm.due = alarm.next(now.shown, &self.shared.face);
            }
        }
        self.shared.changed.notify_one();
    }
}

impl Drop for Alarms {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.get_mut() {
            timer.abort();
        }
    }
}

/// The timer. The clock was looked at `before`.
async fn keep(alarms: Arc<Shared>, mut before: Reading) {
    let hands = &alarms.face.hands;
    loop {
        let now = hands.read();
        let due = alarms.set.lock().due(before, now, &alarms.face);
        before = now;
        for ring in due {
            // Whatever goes wrong there is no reason for the others to be late.
            if catch_unwind(AssertUnwindSafe(|| ring())).is_err() {
                tracing::error!(
                    target: "cave_home_automation::clock",
                    "something that goes by the clock has ended in the middle, and is tried again \
                     at its next time"
                );
            }
        }
        let first = alarms.set.lock().first();
        let Some(first) = first else {
            alarms.changed.notified().await;
            continue;
        };
        let now = hands.read();
        // Negative, and then nothing, if that moment has come already.
        let left = Duration::try_from(first - now.shown).unwrap_or_default();
        tokio::select! {
            () = hands.sleep_until(now.running + left.min(LOOK)) => {}
            () = alarms.changed.notified() => {}
        }
    }
}

impl Set {
    fn first(&self) -> Option<OffsetDateTime> {
        self.alarms.values().filter_map(|alarm| alarm.due).min()
    }

    /// The alarms that ring `now`, in the order in which they were due, when
    /// the clock was looked at `before`.
    fn due(&mut self, before: Reading, now: Reading, face: &Face) -> Vec<Ring> {
        let elapsed = now.running.saturating_sub(before.running);
        // Not negative if the clock has been set back.
        let back = Duration::try_from(before.shown + elapsed - now.shown).unwrap_or_default();
        // What was due since the last look has only been waiting for this one.
        let patience = elapsed.max(LOOK);
        let mut due = Vec::new();
        for alarm in self.alarms.values_mut() {
            if back >= SECOND {
                alarm.rang = alarm.rang.filter(|_| back < DAY);
                alarm.due = alarm.next(now.shown, face);
            }
            let Some(since) = alarm.due.filter(|due| *due <= now.shown) else {
                continue;
            };
            let since = since.max(now.shown - patience);
            alarm.due = alarm.moments.next(since, face);
            if let Some(since) = alarm.due.filter(|due| *due <= now.shown) {
                alarm.rang = Some(now.shown);
                alarm.due = alarm.next(now.shown, face);
                due.push((since, alarm.ring.clone()));
            }
        }
        due.sort_by_key(|(since, _)| *since);
        due.into_iter().map(|(_, ring)| ring).collect()
    }
}

impl Entry {
    /// When it is due from `moment` on. In a second in which it has rung it
    /// does not ring again, nor in one before that.
    fn next(&self, moment: OffsetDateTime, face: &Face) -> Option<OffsetDateTime> {
        let rung = self.rang.map(|rang| rang + SECOND);
        self.moments
            .next(rung.map_or(moment, |rung| rung.max(moment)), face)
    }
}
