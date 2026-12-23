// SPDX-License-Identifier: Apache-2.0
//! Locks on files (flock(2)), which the kernel ends with the program that has
//! them.

use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;
use std::fs::File;
use std::io;

/// A file or folder that is locked until this is dropped.
///
/// To close the file is not enough: a program that another thread starts at this
/// moment has it open as well until it has begun, and would have the lock.
#[derive(Debug)]
pub struct Held(File);

impl Held {
    /// Lock `file`. `None` if somebody else has.
    pub fn new(file: File) -> io::Result<Option<Self>> {
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(Self(file))),
            Err(Errno::WOULDBLOCK) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

#[cfg(test)]
mod tests {
    use super::Held;
    use std::fs::File;

    /// The second descriptor is what a program that is just starting has.
    #[test]
    fn a_lock_ends_although_somebody_has_the_file_open() -> std::io::Result<()> {
        let path = std::env::temp_dir().join(format!("cave-home-held-{}", std::process::id()));
        let file = File::create(&path)?;
        let starting = file.try_clone()?;
        let held = Held::new(file)?;
        assert!(held.is_some());
        assert!(Held::new(File::open(&path)?)?.is_none());
        drop(held);
        assert!(Held::new(File::open(&path)?)?.is_some());
        drop(starting);
        std::fs::remove_file(path)
    }
}
