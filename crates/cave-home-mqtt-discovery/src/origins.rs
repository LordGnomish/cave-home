// SPDX-License-Identifier: Apache-2.0
//! Where each thing of the home was announced, in a file, so that it is the
//! same one after a restart.
//!
//! [`FILE_NAME`] in the data folder has the topics, and the things that were
//! announced at each:
//!
//! ```json
//! {
//!   "version": 1,
//!   "announced": {
//!     "homeassistant/light/reading/config": [["light", "00005E005301"]]
//!   }
//! }
//! ```
//!
//! What it does not say is learned from the next announcement: for a home from
//! before there was this file, and when it cannot be read. One that a later
//! cave-home has written stays as it is (ADR-041).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::Instant;

/// The name of the file in the data folder.
const FILE_NAME: &str = "announced-devices.json";

const VERSION: u64 = 1;

/// A change is written after so long, with what changes in the meantime.
const SOON: Duration = Duration::from_secs(1);

/// And again after so long when that did not work.
const LATER: Duration = Duration::from_secs(60);

/// What tells a thing from all others: its domain and its unique id.
pub type Known = (String, String);

/// The things that were announced, by topic.
pub type Announced = BTreeMap<String, BTreeSet<Known>>;

#[derive(Serialize, Deserialize)]
struct Kept {
    version: u64,
    announced: Announced,
}

/// Which version a file has, whatever else is in it.
#[derive(Deserialize)]
struct Version {
    version: u64,
}

/// The file of one home.
pub struct Origins {
    /// `None` if nothing is to be written.
    path: Option<PathBuf>,
    /// What the file says, `None` if nobody knows.
    says: Option<Announced>,
    /// When it is written.
    due: Option<Instant>,
    writing: Option<JoinHandle<(Announced, io::Result<()>)>>,
    /// Whether the log says that it cannot be written.
    has_failed: bool,
}

impl Origins {
    /// The file in `folder`, and the topic of each thing in it.
    pub fn open(folder: &Path) -> (Self, HashMap<Known, Arc<str>>) {
        let path = folder.join(FILE_NAME);
        let mut origins = Self {
            path: None,
            says: None,
            due: None,
            writing: None,
            has_failed: false,
        };
        match read(&path) {
            Ok(announced) => origins.says = Some(announced),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                origins.says = Some(Announced::new());
            }
            Err(error) if error.kind() == ErrorKind::Unsupported => {
                tracing::warn!(
                    target: "cave_home_mqtt_discovery",
                    "`{}` is from a newer version of cave-home and stays as it is: until you \
                     update, each device that introduces itself first is the right one",
                    path.display()
                );
                return (origins, HashMap::new());
            }
            Err(error) => tracing::warn!(
                target: "cave_home_mqtt_discovery",
                "`{}` cannot be read ({error}) — your home learns anew where your devices \
                 introduce themselves, and each one that does so first is the right one",
                path.display()
            ),
        }
        origins.path = Some(path);
        let mut known = HashMap::new();
        for (topic, things) in origins.says.iter().flatten() {
            let topic: Arc<str> = topic.as_str().into();
            known.extend(things.iter().map(|thing| (thing.clone(), topic.clone())));
        }
        (origins, known)
    }

    /// Something may be different from what the file says.
    pub fn has_changed(&mut self) {
        if self.path.is_some() {
            self.due = self.due.or_else(|| Some(Instant::now() + SOON));
        }
    }

    /// When [`write`](Self::write) is to be called, `None` while one is on its
    /// way.
    pub fn due(&self) -> Option<Instant> {
        self.due.filter(|_| self.writing.is_none())
    }

    /// Begin to write `announced`, unless the file says so already.
    pub fn write(&mut self, announced: Announced) {
        self.due = None;
        let Some(path) = &self.path else {
            return;
        };
        if self.says.as_ref() == Some(&announced) {
            return;
        }
        let path = path.clone();
        self.writing = Some(spawn_blocking(move || {
            let kept = Kept {
                version: VERSION,
                announced,
            };
            let written = write(&path, &kept);
            (kept.announced, written)
        }));
    }

    /// Wait until what is on its way is written, for ever if nothing is. Whoever
    /// stops waiting changes nothing.
    pub async fn written(&mut self) {
        let Some(writing) = &mut self.writing else {
            return std::future::pending().await;
        };
        let written = writing.await;
        self.writing = None;
        let error = match written {
            Ok((announced, Ok(()))) => {
                self.says = Some(announced);
                self.has_failed = false;
                return;
            }
            Ok((_, Err(error))) => error,
            Err(error) => error.into(),
        };
        // It may be there all the same.
        self.says = None;
        self.due = Some(Instant::now() + LATER);
        if !std::mem::replace(&mut self.has_failed, true) {
            tracing::warn!(
                target: "cave_home_mqtt_discovery",
                "where your devices introduce themselves is not saved yet ({error}) — your home \
                 tries it again every minute"
            );
        }
    }

    /// Have `announced` in the file before the end, if something has changed.
    pub async fn finish(&mut self, announced: impl FnOnce() -> Announced) {
        if self.writing.is_some() {
            self.written().await;
        }
        if self.due.is_some() {
            self.write(announced());
        }
        if self.writing.is_some() {
            self.written().await;
        }
    }
}

fn read(path: &Path) -> io::Result<Announced> {
    // Looked at before it is opened: opening something that is no file, a named
    // pipe say, might wait for ever.
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("it is no file"));
    }
    let content = fs::read(path)?;
    let Version { version } = serde_json::from_slice(&content)?;
    if version > VERSION {
        return Err(ErrorKind::Unsupported.into());
    }
    let kept: Kept = serde_json::from_slice(&content)?;
    Ok(kept.announced)
}

/// Have `kept` in the file at `path`, which is there in full at every moment.
fn write(path: &Path, kept: &Kept) -> io::Result<()> {
    let mut content = serde_json::to_vec_pretty(kept)?;
    content.push(b'\n');
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    let unfinished = folder.join(format!(".{FILE_NAME}.unfinished"));
    // What an interrupted write has left.
    match fs::remove_file(&unfinished) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = cave_home_files::create(&unfinished)?;
    let written = file
        .write_all(&content)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&unfinished, path));
    if let Err(error) = written {
        let _ = fs::remove_file(&unfinished);
        return Err(error);
    }
    // The new name is on the disk as well.
    File::open(folder)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::{Announced, FILE_NAME, LATER, Origins, SOON};
    use std::collections::BTreeSet;
    use std::error::Error;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use tokio::time::{Instant, sleep_until};

    fn announced(topic: &str) -> Announced {
        let thing = ("light".to_owned(), "1".to_owned());
        Announced::from([(topic.to_owned(), BTreeSet::from([thing]))])
    }

    /// The disk is not there for a while. It is written when it is, and belongs to
    /// its owner only.
    #[tokio::test(start_paused = true)]
    async fn what_cannot_be_written_is_written_later() -> Result<(), Box<dyn Error>> {
        let name = format!("cave-home-origins-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        let (mut origins, known) = Origins::open(&folder);
        assert!(known.is_empty());
        let begun = Instant::now();
        origins.has_changed();
        for after in [SOON, SOON + LATER, SOON + LATER * 2] {
            let due = origins.due().ok_or("nothing is due")?;
            assert_eq!(due - begun, after);
            sleep_until(due).await;
            if after > SOON + LATER {
                fs::create_dir_all(&folder)?;
            }
            origins.write(announced("a"));
            assert_eq!(origins.due(), None);
            origins.written().await;
        }
        assert_eq!(origins.due(), None);
        let mode = fs::metadata(folder.join(FILE_NAME))?.permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let (_, known) = Origins::open(&folder);
        let topic = known.get(&("light".to_owned(), "1".to_owned()));
        assert_eq!(topic.map(|topic| &**topic), Some("a"));
        // What has changed while it was being written is there at the end.
        origins.write(announced("b"));
        origins.has_changed();
        origins.finish(|| announced("c")).await;
        assert!(fs::read_to_string(folder.join(FILE_NAME))?.contains("\"c\""));
        // What it says already is not written again.
        origins.write(announced("c"));
        assert!(origins.writing.is_none());
        fs::remove_dir_all(&folder)?;
        Ok(())
    }
}
