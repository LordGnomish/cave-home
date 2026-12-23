// SPDX-License-Identifier: Apache-2.0
//! What the broker keeps, on disk ([`storage`](crate::storage)).
//!
//! A disk can take its time, and a memory card takes a lot of it now and then.
//! So nothing that has to do with it happens under the lock of the registry, or
//! in a thread that serves connections. Whenever something is due
//! ([`Schedule`]) there is a thread for it that ends when it is written. It has
//! the lock for as long as it takes to ask the broker for a thousand changes,
//! and lets go of it before it turns to the disk. If the disk does not come
//! back at all, that thread waits, and nobody else.
//!
//! Who looks after the moment is the same as for the [`timer`](super::timer):
//! every `serve_*` call would, and one at a time does.

use super::{Deadline, Hub, Server, in_time, log};
use crate::broker::kept::Clock;
use crate::storage::{Disk, Schedule, Storage, StorageError};
use std::convert::Infallible;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, SystemTime};
use tokio::sync::oneshot;
use tokio::time::{Instant, timeout};

/// How long [`Server::stop`] waits for the disk: 20 seconds.
///
/// A home has a few megabytes, which take a slow card a second or two. A system
/// that shuts down gives a program a minute and a half and more before it ends it
/// itself, and there is something else to be stopped as well.
const LAST_WAIT: Duration = Duration::from_secs(20);

/// The place on disk of a server.
pub(super) struct Saving {
    storage: Mutex<Storage>,
    /// What the file is called.
    file: String,
}

impl Saving {
    /// The storage, once nobody else uses it. After a panic everything is
    /// written anew, as after any other error.
    fn storage(&self) -> MutexGuard<'_, Storage> {
        self.storage.lock().unwrap_or_else(|poisoned| {
            let mut storage = poisoned.into_inner();
            storage.is_lost();
            self.storage.clear_poison();
            storage
        })
    }
}

/// This moment.
fn clock() -> Clock {
    Clock::at(Instant::now().into_std(), SystemTime::now())
}

impl Hub {
    /// Save whenever it is due, for as long as this is polled and nobody else
    /// does it.
    pub(super) async fn keep_saving(self: &Arc<Self>) -> Infallible {
        let _alone = self.saver.lock().await;
        let mut due = self.save_due.subscribe();
        loop {
            let next = Deadline(*due.borrow_and_update());
            // An error would mean that the sender is gone, and it is in `self`.
            if in_time(next, due.changed()).await.is_none() {
                self.save_in_a_thread(false).await;
            }
        }
    }

    /// Save in a thread of its own. The thread begins when this is called, and
    /// goes on when nobody waits for it any more.
    fn save_in_a_thread(self: &Arc<Self>, stopped: bool) -> impl Future<Output = ()> + use<> {
        let (done, is_done) = oneshot::channel();
        let hub = self.clone();
        let thread = thread::Builder::new().name("messages on disk".to_owned());
        let thread = thread.spawn(move || {
            // What the broker has handed out is not on disk. Nobody would try
            // again before something else changes.
            if catch_unwind(AssertUnwindSafe(|| hub.save(stopped))).is_err() {
                hub.has_saved(Err(&io::Error::other("the program has made a mistake")));
            }
            let _ = done.send(());
        });
        if let Err(error) = &thread {
            self.has_saved(Err(error));
        }
        async move {
            // Nobody will say so if there is no thread.
            let _ = is_done.await;
        }
    }

    /// Save what has changed, and wait for the disk. With `stopped` it is the
    /// last time.
    fn save(&self, stopped: bool) {
        let Some(saving) = self.saving.get() else {
            return;
        };
        let mut storage = saving.storage();
        self.enter(|state| {
            if let Some(schedule) = &mut state.schedule {
                schedule.begins(Instant::now().into_std());
            }
        });
        let take = |clock: &Clock, anew| self.state().broker.take_changes(clock, anew);
        let result = storage.save(stopped, clock, take);
        drop(storage);
        self.has_saved(result.as_ref().map(|_| ()));
    }

    /// Saving has ended, and how.
    fn has_saved(&self, result: Result<(), &io::Error>) {
        let is_news = self.enter(|state| {
            let now = Instant::now().into_std();
            let schedule = state.schedule.as_mut();
            schedule.is_some_and(|schedule| schedule.ended(result.is_err(), now))
        });
        if !is_news {
            return;
        }
        match result {
            Ok(()) => log::saved_again(),
            Err(error) => {
                let file = self.saving.get().map(|saving| saving.file.as_str());
                log::cannot_be_saved(file.unwrap_or_default(), error);
            }
        }
    }

    /// Begin to save what there is last. The future is done when that is on
    /// disk, or when it has taken too long.
    pub(super) fn save_last(self: &Arc<Self>) -> impl Future<Output = ()> + use<> {
        let is_kept = self.saving.get().is_some();
        let saved = is_kept.then(|| self.save_in_a_thread(true));
        async move {
            if let Some(saved) = saved {
                if timeout(LAST_WAIT, saved).await.is_err() {
                    log::not_saved_in_time();
                }
            }
        }
    }
}

impl Server {
    /// Keep on `disk` what is to be there after a restart, and go on with what
    /// is there already: the retained messages, the sessions that outlast their
    /// connection, with the messages that wait for a device that sleeps, and the
    /// Wills. Without this call all of it ends with the server.
    ///
    /// Call it last, after everything that sets a limit, and before the
    /// listeners are started and the first [`local_client`](Self::local_client)
    /// is made. A second call changes nothing.
    ///
    /// ```no_run
    /// # use cave_home_mqtt::broker::Broker;
    /// # use cave_home_mqtt::runtime::Server;
    /// # use cave_home_mqtt::storage::{Folder, StorageError};
    /// # fn start(broker: Broker) -> Result<Server, StorageError> {
    /// let folder = Folder::at("/var/lib/cave-home/messaging");
    /// let server = Server::new(broker).with_storage(folder)?;
    /// # Ok(server)
    /// # }
    /// ```
    ///
    /// Changes are collected and written together, as
    /// [`with_save_times`](Self::with_save_times) says. An acknowledgement at
    /// `QoS` 1 or 2 does not wait for the disk, so a power cut costs what has
    /// come since the last time: up to a minute of what is said once, and up to
    /// five of what is soon said again ([`storage`](crate::storage)). A
    /// [stop](Self::stop) costs nothing.
    ///
    /// Nobody waits for the disk but this call and the stop, which gives it 20
    /// seconds. A disk that is full or broken has one line in the log, and
    /// another one when it works again. In between the server goes on without it
    /// and tries again from time to time. The same goes for a file that is
    /// damaged: what can be read of it is there, and the server starts.
    ///
    /// After a power cut the Wills of the clients that were connected then are
    /// published at once: those devices are not there, and say so themselves
    /// when they are back.
    ///
    /// # Errors
    /// [`StorageError::Newer`] when a later version of this program has written
    /// the file. It is not touched. [`StorageError::InUse`] when another program
    /// has the folder; a server lets go of it when it has been stopped, or when
    /// its program has ended.
    pub fn with_storage(self, disk: impl Disk + 'static) -> Result<Self, StorageError> {
        if self.hub.saving.get().is_some() {
            return Ok(self);
        }
        let (storage, kept, found) = Storage::open(disk)?;
        let file = storage.name();
        log::found(&file, &found);
        self.hub.enter(|state| {
            state.broker.set_session_limits(self.limits.of_sessions());
            state.broker.set_retained_limits(self.limits.retained);
            let actions = state.broker.restore(kept, &clock());
            state.apply(actions);
            state.schedule = Some(Schedule::new(self.limits.save_times));
        });
        let storage = Mutex::new(storage);
        // It is empty: that has been asked, and `self` has nobody else yet.
        let _ = self.hub.saving.set(Saving { storage, file });
        // Whoever reads the file next has to know that somebody has gone on from
        // there, also if nothing is written any more before the power fails.
        self.hub.save(false);
        Ok(self)
    }
}
