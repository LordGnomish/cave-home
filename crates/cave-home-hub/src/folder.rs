// SPDX-License-Identifier: Apache-2.0
//! The data folder, which one program at a time has for itself.
//!
//! A home reads its file at the start and then writes all of it
//! ([`crate::storage`]). Of two homes in one folder the last one to write
//! would undo what the other has saved, and the same goes for whatever else a
//! program keeps there.
//!
//! The folder itself is locked while it is open (flock(2)), as Home Assistant
//! locks a file in its folder (`ensure_single_execution`, `runner.py`, release
//! 2026.5.2). The kernel ends such a lock with the program that has it, also
//! when that is killed or the power fails. So none is ever left over, and
//! there is no file that a person could wonder about.

use crate::HomeError;
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use std::fs::{DirBuilder, File};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A data folder that belongs to this program for as long as this or a clone
/// of it is there: no other home starts in it.
///
/// [`Home::prepare`](crate::Home::prepare) takes the folder by itself, and the
/// home lets go of it when it has stopped. A program that has more files in
/// there takes it first, before it reads one of them, and prepares the home
/// with [`Home::prepare_in`](crate::Home::prepare_in). The folder is then free
/// when the program has let go of it as well.
#[derive(Debug, Clone)]
pub struct DataFolder(Arc<Taken>);

#[derive(Debug)]
struct Taken {
    path: PathBuf,
    open: Open,
}

/// The open folder.
#[derive(Debug)]
enum Open {
    Locked(Flock<File>),
    /// Its file system knows no locks.
    Unlocked(File),
}

impl DataFolder {
    /// Take the folder at `path`, which is created if it is missing, for its
    /// owner only.
    ///
    /// On a file system that has no locks for folders, one of another computer
    /// say, the folder is taken all the same. The log says that nothing keeps
    /// others out then.
    ///
    /// # Errors
    /// [`HomeError::InUse`]: another program has it, or this one has taken it
    /// already. [`HomeError::Folder`]: it cannot be created or opened.
    pub fn take(path: impl Into<PathBuf>) -> Result<Self, HomeError> {
        let path = path.into();
        let folder = match open(&path) {
            Ok(folder) => folder,
            Err(reason) => {
                return Err(HomeError::Folder {
                    folder: path,
                    reason,
                });
            }
        };
        match lock(folder, &path) {
            Some(open) => Ok(Self(Arc::new(Taken { path, open }))),
            None => Err(HomeError::InUse { folder: path }),
        }
    }

    /// Where it is, as it was given to [`take`](Self::take).
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0.path
    }

    /// Bring the names of the files in it to the disk.
    pub(crate) fn sync(&self) -> io::Result<()> {
        match &self.0.open {
            Open::Locked(folder) => folder.sync_all(),
            Open::Unlocked(folder) => folder.sync_all(),
        }
    }
}

/// The folder at `path`, open.
fn open(path: &Path) -> io::Result<File> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    File::open(path)
}

/// Lock `folder`, which is at `path`. `None` if somebody else has.
fn lock(folder: File, path: &Path) -> Option<Open> {
    match Flock::lock(folder, FlockArg::LockExclusiveNonblock) {
        Ok(folder) => Some(Open::Locked(folder)),
        Err((_, Errno::EWOULDBLOCK)) => None,
        Err((folder, reason)) => {
            tracing::warn!(
                target: "cave_home_hub",
                "a second cave-home could use the data folder `{}` at the same time: its disk has \
                 no way to prevent that ({reason})",
                path.display()
            );
            Some(Open::Unlocked(folder))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DataFolder, Open, Taken, lock};
    use nix::fcntl::OFlag;
    use std::fs::{File, OpenOptions};
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;
    use std::sync::Arc;

    impl DataFolder {
        /// The folder at `path` on a disk that does not keep what it is given:
        /// fsync(2) is an error for a device like this one.
        pub(crate) fn that_keeps_nothing(path: &Path) -> std::io::Result<Self> {
            let open = Open::Unlocked(File::open("/dev/null")?);
            let path = path.to_owned();
            Ok(Self(Arc::new(Taken { path, open })))
        }
    }

    /// flock(2) does not work with a folder that is open only for its name,
    /// nor with one on some file systems of other computers. A home does not
    /// stay out of use for that.
    #[test]
    fn a_folder_that_cannot_be_locked_is_used_without() -> std::io::Result<()> {
        let path = std::env::temp_dir();
        for _ in 0..2 {
            let only_named = OpenOptions::new()
                .read(true)
                .custom_flags(OFlag::O_PATH.bits())
                .open(&path)?;
            let taken = lock(only_named, &path);
            assert!(matches!(taken, Some(Open::Unlocked(_))), "{taken:?}");
        }
        Ok(())
    }
}
