// SPDX-License-Identifier: Apache-2.0
//! The folder of the store, and all that the store asks of a disk.
//!
//! It is a trait so that a test can have the power fail at every step.

use rustix::fs::{FlockOperation, flock, statvfs};
use std::fmt::Debug;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Result};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// A folder with files. What was written is there after a power cut once it
/// has been brought to the disk: a content by [`Output::sync`], a name by
/// [`Disk::sync_folder`].
pub trait Disk: Debug + Send + Sync {
    /// The names and sizes of the files.
    fn list(&self) -> Result<Vec<(String, u64)>>;
    /// An empty file in the place of whatever has that name.
    fn create(&self, name: &str) -> Result<Box<dyn Output>>;
    /// It can be read for as long as somebody holds it, also when its name is
    /// gone.
    fn open(&self, name: &str) -> Result<Box<dyn Input>>;
    fn rename(&self, from: &str, to: &str) -> Result<()>;
    fn remove(&self, name: &str) -> Result<()>;
    fn sync_folder(&self) -> Result<()>;
    /// How many bytes there is room for.
    fn free(&self) -> Result<u64>;
}

pub trait Output: Debug + Send + Sync {
    fn write_at(&mut self, at: u64, bytes: &[u8]) -> Result<()>;
    fn sync(&mut self) -> Result<()>;
}

pub trait Input: Debug + Send + Sync {
    /// Exactly `len` bytes.
    fn read_at(&self, at: u64, len: usize) -> Result<Vec<u8>>;
}

/// A folder of this computer, for its owner only.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    /// Held, and locked, for as long as the store is open.
    folder: File,
}

impl Folder {
    /// The folder at `path`, which is made if it is missing.
    ///
    /// The error is [`ErrorKind::WouldBlock`] when another store has it open.
    pub fn open(path: &Path) -> Result<Self> {
        DirBuilder::new().recursive(true).mode(0o700).create(path)?;
        let mode = fs::metadata(path)?.permissions().mode();
        if mode & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        // The name of a new folder has to be there after a power cut as well.
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            File::open(parent)?.sync_all()?;
        }
        let folder = File::open(path)?;
        // Two that write would remove each other's files.
        flock(&folder, FlockOperation::NonBlockingLockExclusive)?;
        Ok(Self {
            path: path.into(),
            folder,
        })
    }
}

impl Disk for Folder {
    fn list(&self) -> Result<Vec<(String, u64)>> {
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.path)? {
            let entry = entry?;
            let about = entry.metadata()?;
            // A name of other letters is none the store has given.
            if let (true, Ok(name)) = (about.is_file(), entry.file_name().into_string()) {
                files.push((name, about.size()));
            }
        }
        files.sort();
        Ok(files)
    }

    fn create(&self, name: &str) -> Result<Box<dyn Output>> {
        let path = self.path.join(name);
        match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut new = OpenOptions::new();
        let file = new.write(true).create_new(true).mode(0o600).open(path)?;
        Ok(Box::new(file))
    }

    fn open(&self, name: &str) -> Result<Box<dyn Input>> {
        Ok(Box::new(File::open(self.path.join(name))?))
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        fs::rename(self.path.join(from), self.path.join(to))
    }

    fn remove(&self, name: &str) -> Result<()> {
        fs::remove_file(self.path.join(name))
    }

    fn sync_folder(&self) -> Result<()> {
        self.folder.sync_all()
    }

    fn free(&self) -> Result<u64> {
        let about = statvfs(&self.path)?;
        Ok(about.f_bavail.saturating_mul(about.f_frsize))
    }
}

impl Output for File {
    fn write_at(&mut self, at: u64, bytes: &[u8]) -> Result<()> {
        self.write_all_at(bytes, at)
    }

    fn sync(&mut self) -> Result<()> {
        self.sync_data()
    }
}

impl Input for File {
    fn read_at(&self, at: u64, len: usize) -> Result<Vec<u8>> {
        let mut bytes = vec![0; len];
        self.read_exact_at(&mut bytes, at)?;
        Ok(bytes)
    }
}
