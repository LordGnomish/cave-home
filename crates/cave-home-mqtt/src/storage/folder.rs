// SPDX-License-Identifier: Apache-2.0
//! A [`Disk`] with real files.

use super::{Disk, InUse};
use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// The file, and what the others are called that there can be next to it.
const FILE: &str = "messages";
const NEW: &str = "messages.new";
const ASIDE: &str = "messages.unreadable";
const LOCK: &str = "messages.lock";

/// A folder with the file in it. It is made if it is not there.
///
/// One program at a time can use it. It has a lock (flock(2)) on a file that is
/// there for nothing else, `messages.lock`, with the number of its process in it.
/// The system takes the lock away when the program ends, however it ends, and the
/// file stays.
///
/// What devices say is nobody else's business, so only the user the program runs
/// as may read the files.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    /// The file, once something has been written to it.
    file: Option<File>,
    /// The new one, while there is one.
    new: Option<File>,
    /// The file with the lock, for as long as that is held.
    lock: Option<File>,
}

impl Folder {
    /// The folder at `path`.
    #[must_use]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            file: None,
            new: None,
            lock: None,
        }
    }

    /// The file for the lock, open.
    fn lock_file(&self) -> io::Result<File> {
        fs::create_dir_all(&self.path)?;
        let mut options = options();
        let options = options.read(true).write(true).create(true).truncate(false);
        options.open(self.path.join(LOCK))
    }

    /// Have the names in the folder on disk as they are now. A name is not
    /// there after a power cut otherwise, however whole its file is.
    fn sync_names(&self) -> io::Result<()> {
        File::open(&self.path)?.sync_all()
    }

    /// If `result` is an error, the new file is of no use. It goes, so that it
    /// does not take the last room on a disk that is full.
    fn or_give_up<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if result.is_err() {
            self.new = None;
            let _ = fs::remove_file(self.path.join(NEW));
        }
        result
    }

    /// The new file.
    fn new_file(&mut self) -> io::Result<&mut File> {
        let new = self.new.as_mut();
        new.ok_or_else(|| io::Error::other("no new file has been begun"))
    }
}

/// How the files are opened for writing.
fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

fn written(path: &Path) -> String {
    path.display().to_string()
}

impl Disk for Folder {
    fn claim(&mut self) -> Result<(), InUse> {
        if self.lock.is_some() {
            return Ok(());
        }
        let Ok(mut file) = self.lock_file() else {
            return Ok(());
        };
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {
                // It is only told to a person who starts a second one, and need
                // not outlast a power cut.
                let number = std::process::id().to_string();
                let _ = file
                    .set_len(0)
                    .and_then(|()| file.write_all(number.as_bytes()));
                self.lock = Some(file);
                Ok(())
            }
            Err(Errno::WOULDBLOCK) => {
                let mut number = String::new();
                let _ = file.take(20).read_to_string(&mut number);
                Err(InUse {
                    by: number.parse().ok(),
                })
            }
            // There are file systems that have no locks.
            Err(_) => Ok(()),
        }
    }

    fn release(&mut self) {
        self.lock = None;
    }

    fn folder(&self) -> String {
        written(&self.path)
    }

    fn name(&self) -> String {
        written(&self.path.join(FILE))
    }

    fn read(&mut self) -> io::Result<Option<Box<dyn Read + '_>>> {
        match File::open(self.path.join(FILE)) {
            Ok(file) => Ok(Some(Box::new(file))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut file = match self.file.take() {
            Some(file) => file,
            None => options().append(true).open(self.path.join(FILE))?,
        };
        file.write_all(bytes)?;
        file.sync_data()?;
        self.file = Some(file);
        Ok(())
    }

    fn begin(&mut self) -> io::Result<()> {
        self.file = None;
        fs::create_dir_all(&self.path)?;
        let mut options = options();
        let options = options.write(true).create(true).truncate(true);
        self.new = Some(options.open(self.path.join(NEW))?);
        Ok(())
    }

    fn add(&mut self, bytes: &[u8]) -> io::Result<()> {
        let result = self.new_file()?.write_all(bytes);
        self.or_give_up(result)
    }

    fn replace(&mut self) -> io::Result<()> {
        let mut result = self.new_file()?.sync_all();
        if result.is_ok() {
            result = fs::rename(self.path.join(NEW), self.path.join(FILE));
        }
        self.or_give_up(result)?;
        // What is written from now on goes behind what has been written to it.
        self.file = self.new.take();
        self.sync_names()
    }

    fn set_aside(&mut self) -> io::Result<String> {
        self.file = None;
        let aside = self.path.join(ASIDE);
        fs::rename(self.path.join(FILE), &aside)?;
        self.sync_names()?;
        Ok(written(&aside))
    }
}
