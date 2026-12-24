// SPDX-License-Identifier: Apache-2.0
//! Who is signed in, together with the file that says so after the next start
//! ([`crate::kept`]).
//!
//! Whoever signs out is out. Only when that is written down it is for good: the
//! next start would bring them back.

use crate::kept::KeptFile;
use crate::sessions::{Id, Sessions};
use crate::streams::Streams;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::SystemTime;
use tokio::task::spawn_blocking;

pub struct Register {
    sessions: Arc<Sessions>,
    streams: Arc<Streams>,
    /// Whoever holds it looks who is signed in and writes that down. So a list
    /// of before never comes after a newer one.
    file: Mutex<KeptFile>,
}

impl Register {
    pub const fn new(sessions: Arc<Sessions>, streams: Arc<Streams>, file: KeptFile) -> Self {
        Self {
            sessions,
            streams,
            file: Mutex::new(file),
        }
    }

    /// Bring the file up to date. A session with an open page is used all the
    /// time.
    pub async fn save(self: &Arc<Self>, today: SystemTime) {
        let register = self.clone();
        // It waits for the disk.
        let saved = spawn_blocking(move || {
            let mut file = register.file.lock();
            let in_use = register.streams.sessions();
            file.save(register.sessions.to_keep(&in_use, today))
        });
        let _ = saved.await;
    }

    /// Sign out the session `one`, or with `None` everybody, and end their
    /// pages. Returns whether that is for good: when it cannot be written down
    /// they are out until the next start, or for good if it can be before that.
    pub async fn sign_out(self: &Arc<Self>, one: Option<Id>, today: SystemTime) -> bool {
        let register = self.clone();
        let signed_out = spawn_blocking(move || {
            let mut file = register.file.lock();
            let in_use = register.streams.sessions();
            let mut kept = register.sessions.to_keep(&in_use, today);
            let ended: Vec<Id> = match one {
                Some(id) => kept.remove(&id).map(|_| id).into_iter().collect(),
                None => std::mem::take(&mut kept).into_keys().collect(),
            };
            let is_for_good = file.save(kept);
            for id in ended {
                register.sessions.end(id);
                register.streams.end_of(id);
            }
            // Until now nobody could write down that they are still in.
            drop(file);
            is_for_good
        });
        signed_out.await.unwrap_or(false)
    }
}

#[cfg(test)]
impl Register {
    /// Nobody can write the file until this is dropped.
    pub fn hold(&self) -> impl Drop + '_ {
        self.file.lock()
    }
}
