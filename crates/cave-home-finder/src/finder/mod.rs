// SPDX-License-Identifier: Apache-2.0
//! The finder, from its start to its stop.

mod engine;

use crate::book::Book;
use crate::found::{Change, Found, Known};
use crate::net::Interfaces;
use crate::ports::Ports;
use crate::sticks::StickPlaces;
use crate::store::{Kept, Read, Store};
use crate::words::{self, FinderError, Trouble};
use engine::Engine;
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;

/// So many changes are kept for a reader that is slow.
const KEPT_CHANGES: usize = 256;

/// What the finder has to know.
#[derive(Debug, Clone)]
pub struct Config {
    /// The folder in which the hub keeps its files. It is made if it is not
    /// there.
    pub data_dir: PathBuf,
    /// What the home has already. See [`Finder::set_known`].
    pub known: Vec<Known>,
    pub interfaces: Interfaces,
    /// Where to look for sticks; none to not look for them.
    pub sticks: Option<StickPlaces>,
    /// How long a device has to say everything about itself before it is in
    /// the list. Many can be seen in several ways, and answer in one after the
    /// other.
    pub settle: Duration,
    /// How long a network can be away before its devices are gone: a Wi-Fi that
    /// begins again needs less than two minutes.
    pub away: Duration,
    pub ports: Ports,
}

impl Config {
    /// Everything as a home needs it.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            known: Vec::new(),
            interfaces: Interfaces::Home,
            sticks: Some(StickPlaces::default()),
            settle: Duration::from_secs(2),
            away: Duration::from_secs(120),
            ports: Ports::default(),
        }
    }
}

/// What the finder and its readers have in common.
#[derive(Debug)]
struct Shared {
    list: Vec<Found>,
    troubles: Vec<Trouble>,
    /// Gone when the finder has ended, so that every reader comes to an end.
    changes: Option<broadcast::Sender<Change>>,
}

enum Command {
    SetKnown(Vec<Known>),
    LookAgain,
    /// Whether to ignore the device or to notice it again.
    Ignore(String, bool, oneshot::Sender<Result<(), FinderError>>),
}

/// Looks for devices until it is stopped. When it is dropped it stops as well,
/// a little later.
#[derive(Debug)]
pub struct Finder {
    commands: mpsc::UnboundedSender<Command>,
    shared: Arc<Mutex<Shared>>,
    task: JoinHandle<()>,
}

impl Finder {
    /// Begin to look around. Without a network it waits for one.
    ///
    /// # Errors
    /// The file with the devices of the last time is there and cannot be read,
    /// or this is not called inside a tokio runtime.
    pub fn start(config: Config) -> Result<Self, FinderError> {
        let runtime = Handle::try_current().map_err(|_| FinderError::NoRuntime)?;
        let store = Store::new(config.data_dir.clone());
        let kept = match store.read() {
            Ok(Read::Kept(kept)) => kept,
            Ok(Read::Damaged) => {
                tracing::warn!("{}", words::damaged(&store.path()));
                Kept::default()
            }
            Err(reason) => {
                let path = store.path();
                return Err(FinderError::Unreadable { path, reason });
            }
        };
        let mut book = Book::new(kept, config.settle, Instant::now());
        book.set_known(config.known.clone());
        let (changes, _) = broadcast::channel(KEPT_CHANGES);
        let shared = Arc::new(Mutex::new(Shared {
            list: book.list(),
            troubles: Vec::new(),
            changes: Some(changes),
        }));
        let (commands, orders) = mpsc::unbounded_channel();
        let engine = Engine::new(config, book, store, Arc::clone(&shared));
        let task = runtime.spawn(engine.run(orders));
        Ok(Self {
            commands,
            shared,
            task,
        })
    }

    /// What is there now, with what the home has and what is ignored; the
    /// `standing` of each says which it is.
    #[must_use]
    pub fn list(&self) -> Vec<Found> {
        self.shared.lock().list.clone()
    }

    /// What is there now, and all that changes from this moment on.
    #[must_use]
    pub fn watch(&self) -> (Vec<Found>, Changes) {
        let shared = self.shared.lock();
        let changes = shared.changes.as_ref().map(broadcast::Sender::subscribe);
        (shared.list.clone(), Changes(changes))
    }

    /// What keeps the finder from finding everything at the moment.
    #[must_use]
    pub fn troubles(&self) -> Vec<Trouble> {
        self.shared.lock().troubles.clone()
    }

    /// Say what the home has now: after a device was taken in, was removed, or
    /// has another address. This takes the place of what was said before.
    pub fn set_known(&self, known: Vec<Known>) {
        // It only fails when the finder has ended, and then nobody asks.
        let _ = self.commands.send(Command::SetKnown(known));
    }

    /// Ask the network at once and more often for a while: somebody is waiting
    /// for a device.
    pub fn look_again(&self) {
        let _ = self.commands.send(Command::LookAgain);
    }

    /// This device is of no interest, now and after every restart.
    ///
    /// # Errors
    /// There is no such device, or it cannot be saved. Then it is ignored until
    /// the next restart.
    pub async fn ignore(&self, id: &str) -> Result<(), FinderError> {
        self.set_ignored(id, true).await
    }

    /// Take back what [`ignore`](Self::ignore) has done. It works for devices
    /// that are not there at the moment as well.
    ///
    /// # Errors
    /// Such a device was not ignored, or it cannot be saved.
    pub async fn notice_again(&self, id: &str) -> Result<(), FinderError> {
        self.set_ignored(id, false).await
    }

    async fn set_ignored(&self, id: &str, ignore: bool) -> Result<(), FinderError> {
        let (answer, result) = oneshot::channel();
        self.commands
            .send(Command::Ignore(id.to_owned(), ignore, answer))
            .map_err(|_| FinderError::Stopped)?;
        result.await.map_err(|_| FinderError::Stopped)?
    }

    /// Stop. When this is over, nothing is sent or heard any more, and what
    /// was found is in the file.
    pub async fn stop(self) {
        let Self { commands, task, .. } = self;
        drop(commands);
        if let Err(error) = task.await {
            tracing::error!(%error, "the finder has ended by itself");
        }
    }
}

/// What changes, one after the other.
#[derive(Debug)]
pub struct Changes(Option<broadcast::Receiver<Change>>);

impl Changes {
    /// The next change; none when the finder has stopped.
    pub async fn next(&mut self) -> Option<Change> {
        match self.0.as_mut()?.recv().await {
            Ok(change) => Some(change),
            Err(RecvError::Lagged(_)) => Some(Change::Missed),
            Err(RecvError::Closed) => None,
        }
    }
}
