// SPDX-License-Identifier: Apache-2.0
//! Writes down what is to be remembered, beside everything else: a disk can take
//! its time. What is only useful for the next start is gathered for a while, so
//! that fifty devices that come back at once are written down once.

use super::LOG;
use crate::store::{Known, Store, StoreError};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tokio::task::spawn_blocking;
use tokio::time::timeout;

/// How long things are gathered.
const WHILE: Duration = Duration::from_secs(2);

pub struct Keeper {
    store: Mutex<Store>,
    /// Whoever writes has this, so that the newest is written last.
    writing: Mutex<()>,
    is_behind: AtomicBool,
    news: Notify,
}

impl Keeper {
    pub fn new(store: Store) -> Self {
        Self {
            store: Mutex::new(store),
            writing: Mutex::default(),
            is_behind: AtomicBool::new(false),
            news: Notify::new(),
        }
    }

    /// Remember what is new about a device, some time soon.
    pub fn note(&self, device: Known) {
        if self.store.lock().note(device) {
            self.is_behind.store(true, Ordering::Release);
            self.news.notify_one();
        }
    }

    /// What is known of the device `node`.
    pub fn get(&self, node: u64) -> Option<Known> {
        let store = self.store.lock();
        store.devices().iter().find(|one| one.node == node).cloned()
    }

    /// Remember a device, and return when it is written down.
    pub async fn put(self: &Arc<Self>, device: Known) -> Result<(), StoreError> {
        self.store.lock().note(device);
        self.write().await
    }

    /// Forget a device, and return when that is written down.
    pub async fn forget(self: &Arc<Self>, node: u64) -> Result<(), StoreError> {
        self.store.lock().strike(node);
        self.write().await
    }

    async fn write(self: &Arc<Self>) -> Result<(), StoreError> {
        let keeper = self.clone();
        let written = spawn_blocking(move || {
            let turn = keeper.writing.lock();
            keeper.is_behind.store(false, Ordering::Release);
            let file = keeper.store.lock().file();
            let written = file.write();
            drop(turn);
            written
        });
        // It is not stopped in the middle.
        written.await.unwrap_or(Ok(()))
    }

    /// Write down what has been noted, if there is anything.
    pub async fn catch_up(self: &Arc<Self>) {
        if self.is_behind.load(Ordering::Acquire) {
            if let Err(error) = self.write().await {
                tracing::error!(target: LOG, "{error}");
            }
        }
    }

    /// Write down what is noted, until the hub stops.
    pub async fn run(self: Arc<Self>, mut stop: watch::Receiver<bool>) {
        loop {
            let has_news = tokio::select! {
                () = self.news.notified() => true,
                _ = stop.wait_for(|stop| *stop) => false,
            };
            let more = timeout(WHILE, stop.wait_for(|stop| *stop));
            let stopped = !has_news || more.await.is_ok();
            self.catch_up().await;
            if stopped {
                return;
            }
        }
    }
}
