// SPDX-License-Identifier: Apache-2.0
//! A small file that is there again after a restart.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The most such a file has. It is a few hundred bytes for each counter.
const MOST: u64 = 1024 * 1024;

/// How long what is counted waits to be written. Many hubs have their files on
/// a card that wears out by writing, and a counter makes up for it after a
/// restart.
const EVERY: Duration = Duration::from_secs(4 * 60);

/// A value in a file. Without a file it lasts as long as the program.
#[derive(Debug)]
pub struct Kept {
    path: Option<PathBuf>,
    /// What is in the file.
    saved: String,
    /// Whether the log says already that it cannot be written.
    has_failed: bool,
    /// When it was written last.
    written: Option<Instant>,
}

impl Kept {
    #[must_use]
    pub const fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            saved: String::new(),
            has_failed: false,
            written: None,
        }
    }

    /// [`load`](Self::load) where nobody waits for the disk.
    pub async fn loaded<T>(self) -> (Self, T)
    where
        T: DeserializeOwned + Default + Send + 'static,
    {
        self.elsewhere(Self::load).await
    }

    /// [`save`](Self::save) where nobody waits for the disk.
    pub async fn saved(self, value: impl Serialize + Send + 'static) -> Self {
        let (kept, ()) = self.elsewhere(move |kept| kept.save(&value)).await;
        kept
    }

    /// The same, if it was not written for a while.
    pub async fn saved_now_and_then(self, value: impl Serialize + Send + 'static) -> Self {
        let is_due = self.written.is_none_or(|then| then.elapsed() >= EVERY);
        if is_due {
            self.saved(value).await
        } else {
            self
        }
    }

    async fn elsewhere<T: Default + Send + 'static>(
        mut self,
        work: impl FnOnce(&mut Self) -> T + Send + 'static,
    ) -> (Self, T) {
        let work = move || {
            let done = work(&mut self);
            (self, done)
        };
        let done = tokio::task::spawn_blocking(work).await;
        done.unwrap_or_else(|_| (Self::new(None), T::default()))
    }

    /// What was kept, or the beginning of something new if there is nothing or
    /// if it cannot be read.
    pub fn load<T: DeserializeOwned + Default>(&mut self) -> T {
        let Some(path) = &self.path else {
            return T::default();
        };
        let read = || {
            let mut text = String::new();
            fs::File::open(path)?.take(MOST).read_to_string(&mut text)?;
            let value = serde_json::from_str(&text)?;
            Ok::<_, io::Error>((text, value))
        };
        match read() {
            Ok((text, value)) => {
                self.saved = text;
                value
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => T::default(),
            Err(error) => {
                tracing::warn!(
                    target: "cave_home_energy",
                    "what was counted today in `{}` cannot be read ({error}) — counting begins \
                     anew",
                    path.display()
                );
                T::default()
            }
        }
    }

    /// Write `value`, if the file does not have it already.
    pub fn save(&mut self, value: &impl Serialize) {
        let Some(path) = &self.path else {
            return;
        };
        let Ok(text) = serde_json::to_string(value) else {
            return;
        };
        if text == self.saved {
            return;
        }
        // Whole or not at all, also when the power fails.
        let next = path.with_extension("new");
        let write = || {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&next)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&next, path)
        };
        match write() {
            Ok(()) => {
                self.saved = text;
                self.has_failed = false;
                self.written = Some(Instant::now());
            }
            Err(error) if !self.has_failed => {
                self.has_failed = true;
                tracing::warn!(
                    target: "cave_home_energy",
                    "what is counted today cannot be saved in `{}` ({error}) — after a restart \
                     counting begins anew",
                    path.display()
                );
            }
            Err(_) => {}
        }
    }
}
