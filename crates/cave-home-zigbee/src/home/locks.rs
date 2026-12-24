// SPDX-License-Identifier: Apache-2.0
//! Locks of doors: Door Lock (ZCL revision 8, 7.3).
//!
//! Somebody relies on what the home says about a door. So its state is only ever
//! what the lock itself has said:
//!
//! - After an order it is `locking` or `unlocking` until the lock says that it is
//!   there. The answer to the order does not count for that: it only says that the
//!   lock has understood (7.3.2.16.1). An answer that says no is an error for
//!   whoever has given the order.
//! - The lock is asked a few times after an order, and now and then besides, more
//!   often if it does not report by itself.
//! - If it does not answer, its state is `unknown`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cave_home_hub::command::Lock;
use cave_home_hub::{Attributes, BoxFuture, Command, Control, ControlError};
use serde_json::json;
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

use super::entities::Values;
use super::lights::refused;
use crate::mesh::{DoorLock, Eui64, LOCK, LOCK_STATE, Mesh, MeshError};
use crate::zcl::data_type::AttributeValue;

const LOCK_DOOR: u8 = 0x00;
const UNLOCK_DOOR: u8 = 0x01;

/// `LockState` (Table 7-9).
const LOCKED: u64 = 1;
const UNLOCKED: u64 = 2;

/// What a code looks like that is typed at a door.
const CODE: &str = r"^\d+$";

/// How long nothing has to be heard of a lock that reports before it is asked. It
/// is told to report every hour.
const LATE: Duration = Duration::from_secs(70 * 60);

/// What is known of a lock besides its values.
#[derive(Default)]
struct Watched {
    /// The number of the last order.
    number: u64,
    /// The `LockState` it is to get to, while it is on its way.
    wanted: Option<u64>,
    /// When it has said its state last.
    heard: Option<Instant>,
    /// Whether it was asked in vain since then.
    is_silent: bool,
    /// Whether somebody is asking it now, not after an order.
    is_asked: bool,
}

/// One lock, for whoever gives it orders and for whoever shows it.
pub struct Watch {
    watched: Mutex<Watched>,
    place: (Eui64, u8),
    /// Told when something else is to be shown.
    news: UnboundedSender<(Eui64, u8)>,
}

/// The locks of a device, by endpoint.
pub type Watches = HashMap<u8, Arc<Watch>>;

impl Watch {
    pub fn new(place: (Eui64, u8), news: UnboundedSender<(Eui64, u8)>) -> Self {
        Self {
            watched: Mutex::default(),
            place,
            news,
        }
    }

    fn watched(&self) -> MutexGuard<'_, Watched> {
        self.watched.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn show(&self) {
        // Nobody shows anything any more when the home stops.
        let _ = self.news.send(self.place);
    }

    /// The lock has said its state.
    pub fn heard(&self, value: &AttributeValue) {
        let mut watched = self.watched();
        watched.heard = Some(Instant::now());
        watched.is_silent = false;
        if watched.wanted.is_some() && watched.wanted == value.as_u64() {
            watched.wanted = None;
        }
    }

    /// Nobody can reach it. What it was asked for is over.
    pub fn is_away(&self) {
        let mut watched = self.watched();
        watched.number += 1;
        watched.wanted = None;
        watched.heard = None;
    }

    /// What is to be shown instead of the state it has told, if anything.
    pub fn instead(&self) -> Option<&'static str> {
        let watched = self.watched();
        match watched.wanted {
            Some(LOCKED) => Some("locking"),
            Some(_) => Some("unlocking"),
            None => watched.is_silent.then_some("unknown"),
        }
    }

    /// An order begins, with the number that is returned.
    fn begin(&self, wanted: u64) -> u64 {
        let mut watched = self.watched();
        watched.number += 1;
        watched.wanted = Some(wanted);
        let number = watched.number;
        drop(watched);
        self.show();
        number
    }

    fn is_on_its_way(&self, number: u64) -> bool {
        let watched = self.watched();
        watched.number == number && watched.wanted.is_some()
    }

    /// The order with `number` is over, whatever has come of it.
    fn end(&self, number: u64, is_silent: bool) {
        let mut watched = self.watched();
        if watched.number != number || watched.wanted.is_none() {
            return;
        }
        watched.wanted = None;
        watched.is_silent = is_silent;
        drop(watched);
        self.show();
    }

    /// Ask the lock how it is if nothing has been heard of it for long.
    pub fn look(self: &Arc<Self>, mesh: &Mesh, lock: DoorLock) {
        let silence = mesh.timing().lock_silence;
        let patience = if lock.reports {
            silence.max(LATE)
        } else {
            silence
        };
        {
            let mut watched = self.watched();
            let is_due = watched.heard.is_none_or(|at| at.elapsed() >= patience);
            if watched.is_asked || watched.wanted.is_some() || !is_due {
                return;
            }
            watched.is_asked = true;
        }
        let (watch, mesh) = (self.clone(), mesh.clone());
        tokio::spawn(async move {
            let begin = Instant::now();
            let has_answered = timeout(silence, watch.ask(&mesh)).await;
            let mut watched = watch.watched();
            watched.is_asked = false;
            let is_late = watched.heard.is_none_or(|at| at < begin);
            if has_answered != Ok(true) && is_late {
                watched.is_silent = true;
                drop(watched);
                watch.show();
            }
        });
    }

    /// Whether the lock says its state. That comes as a value of its own.
    async fn ask(&self, mesh: &Mesh) -> bool {
        let (address, endpoint) = self.place;
        let read = mesh.read(address, endpoint, LOCK, &[LOCK_STATE]).await;
        read.is_ok_and(|values| !values.is_empty())
    }

    /// Ask a few times what has become of the order with `number`.
    async fn follow(&self, mesh: &Mesh, number: u64) {
        let timing = mesh.timing();
        let begin = Instant::now();
        let mut has_answered = false;
        let looks = timing.lock_looks;
        for (place, after) in looks.iter().enumerate() {
            sleep_until(begin + *after).await;
            if !self.is_on_its_way(number) {
                return;
            }
            // Until the next time it is asked.
            let end = looks.get(place + 1).copied();
            let end = begin + end.unwrap_or(*after + timing.answer);
            has_answered = timeout_at(end, self.ask(mesh)).await == Ok(true);
        }
        // What it has said last is on its way to whoever shows it.
        tokio::task::yield_now().await;
        self.end(number, !has_answered);
    }
}

/// The state of a lock. One that is not fully locked is not locked (Table 7-9).
pub fn state(lock: DoorLock, value: &Values<'_>) -> (String, Attributes) {
    let state = match value(LOCK, LOCK_STATE).and_then(AttributeValue::as_u64) {
        Some(LOCKED) => "locked",
        Some(0 | UNLOCKED) => "unlocked",
        _ => "unknown",
    };
    let mut attributes = Attributes::new();
    if lock.needs_code {
        attributes.insert("code_format".to_owned(), json!(CODE));
    }
    (state.to_owned(), attributes)
}

/// The way to a lock.
pub struct Door {
    pub mesh: Mesh,
    pub watch: Arc<Watch>,
}

/// Give the order, and see to what comes of it.
async fn order(
    mesh: Mesh,
    watch: Arc<Watch>,
    command: u8,
    payload: Vec<u8>,
) -> Result<(), ControlError> {
    let wanted = if command == LOCK_DOOR {
        LOCKED
    } else {
        UNLOCKED
    };
    let number = watch.begin(wanted);
    let (address, endpoint) = watch.place;
    let answer = mesh.order(address, endpoint, LOCK, command, &payload).await;
    let error = match answer {
        Ok(()) => None,
        Err(MeshError::Refused) => {
            // It is as it was.
            watch.end(number, false);
            return Err(ControlError::Unsuitable(
                "the lock has not obeyed — look whether its code is right, and whether \
                 something is in its way"
                    .to_owned(),
            ));
        }
        Err(MeshError::NoReply) => Some(ControlError::Unreachable(
            "the lock has not said whether it obeys — look at the door".to_owned(),
        )),
        Err(error) => {
            // The order may have arrived all the same.
            watch.end(number, true);
            return Err(refused(error));
        }
    };
    tokio::spawn(async move { watch.follow(&mesh, number).await });
    error.map_or(Ok(()), Err)
}

impl Control for Door {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let (command, code) = match command {
                Command::Lock(Lock::Lock, code) => (LOCK_DOOR, code),
                Command::Lock(Lock::Unlock, code) => (UNLOCK_DOOR, code),
                _ => return Err(ControlError::NotSupported),
            };
            let code = code.as_ref().map_or("", |code| code.as_str());
            // A text with its length in front (7.3.2.15.1).
            let length = u8::try_from(code.len()).map_err(|_| ControlError::NotSupported)?;
            let mut payload = vec![length];
            payload.extend_from_slice(code.as_bytes());
            let (mesh, watch) = (self.mesh.clone(), self.watch.clone());
            // Whoever waits may go. The order is seen to all the same.
            let done = tokio::spawn(order(mesh, watch, command, payload)).await;
            done.unwrap_or_else(|error| Err(ControlError::Unreachable(error.to_string())))
        })
    }
}
