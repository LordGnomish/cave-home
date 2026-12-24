// SPDX-License-Identifier: Apache-2.0
//! Writes down what is to be remembered, beside everything else: a disk can take
//! its time. What is only useful for the next start is gathered for a while, so
//! that fifty devices that come back at once are written down once.

use super::LOG;
use crate::store::{Known, Store, StoreError};
use parking_lot::Mutex;
use std::io;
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

    /// The numbers of all devices that belong to the home.
    pub fn nodes(&self) -> Vec<u64> {
        let store = self.store.lock();
        store.devices().iter().map(|one| one.node).collect()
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
            if written.is_err() {
                keeper.is_behind.store(true, Ordering::Release);
            }
            drop(turn);
            written
        });
        // It is not stopped in the middle.
        match written.await {
            Ok(written) => written,
            Err(ended) => {
                self.is_behind.store(true, Ordering::Release);
                Err(self.store.lock().file().unwritten(io::Error::other(ended)))
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FILE_NAME;
    use std::fs;
    use std::path::PathBuf;
    use tokio::time::sleep;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A folder of its own, removed when the test is over.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> io::Result<Self> {
            let name = format!("cave-home-matter-keeper-{}-{name}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const fn device(node: u64) -> Known {
        Known {
            node,
            maker: 0xFFF1,
            product: 0x8000,
            address: None,
            last_event: None,
            last_session: None,
        }
    }

    /// A keeper of some devices that runs, and how many of them the file has.
    struct Kept {
        folder: Folder,
        keeper: Arc<Keeper>,
        stop: watch::Sender<bool>,
        running: tokio::task::JoinHandle<()>,
    }

    impl Kept {
        async fn new(name: &str) -> Result<Self, Box<dyn std::error::Error>> {
            let folder = Folder::new(name)?;
            let keeper = Arc::new(Keeper::new(Store::open(&folder.0)?));
            for node in 1..=50 {
                keeper.put(device(node)).await?;
            }
            let (stop, stopped) = watch::channel(false);
            let running = tokio::spawn(keeper.clone().run(stopped));
            Ok(Self {
                folder,
                keeper,
                stop,
                running,
            })
        }

        fn news(&self, node: u64) {
            self.keeper.note(Known {
                last_event: Some(node),
                ..device(node)
            });
        }

        fn written(&self) -> Result<usize, StoreError> {
            let store = Store::open(&self.folder.0)?;
            let new = store
                .devices()
                .iter()
                .filter(|one| one.last_event.is_some());
            Ok(new.count())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn what_many_devices_say_is_written_down_together() -> TestResult {
        let kept = Kept::new("many").await?;
        for node in 1..=50 {
            kept.news(node);
            sleep(Duration::from_millis(30)).await;
        }
        // It is gathered for two seconds, and one and a half are over.
        assert_eq!(kept.written()?, 0);
        sleep(Duration::from_secs(1)).await;
        while kept.keeper.is_behind.load(Ordering::Acquire) || kept.written()? == 0 {
            sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(kept.written()?, 50);
        Ok(())
    }

    /// The disk is full for a while. The stop is the last chance.
    #[tokio::test(start_paused = true)]
    async fn what_could_not_be_written_is_tried_again_at_the_end() -> TestResult {
        let kept = Kept::new("full").await?;
        let in_the_way = kept.folder.0.join(format!(".{FILE_NAME}.unfinished"));
        fs::create_dir(&in_the_way)?;
        assert!(kept.keeper.forget(1).await.is_err());
        kept.news(2);
        sleep(Duration::from_secs(3)).await;
        fs::remove_dir(&in_the_way)?;
        kept.stop.send(true)?;
        kept.running.await?;
        kept.keeper.catch_up().await;
        let store = Store::open(&kept.folder.0)?;
        assert_eq!(store.devices().len(), 49);
        Ok(())
    }
}
