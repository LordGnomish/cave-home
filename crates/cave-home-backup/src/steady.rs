// SPDX-License-Identifier: Apache-2.0
//! Files that somebody may be writing, read as they were at one moment.
//!
//! A file that is replaced by a new one is no difficulty: whoever has the old
//! one open reads the old one to its end. One that is written in place may
//! change between two reads. That is noticed in one of two ways:
//!
//! - The file system says that nothing was written: size and times are after
//!   the reading what they were before. The times go by the clock of the
//!   kernel, which moves a hundred times a second or more, so a file that has
//!   just been written may change once more without another time. It has to have
//!   been left alone for a moment before ([`SETTLED`]).
//! - Otherwise it is read once more. If a log only ever grows, or is filled
//!   from its beginning, and reads the same twice, then it was just that
//!   between the two.
//!
//! The history fills a file of a megabyte that way, every second. So a file of
//! up to [`SMALL`] is read into the memory first, twice in a row, which takes a
//! moment; before the first of it is encrypted the history could write again.

use crate::copying::Sum;
use sha2::{Digest, Sha256};
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long ago the last change has to be before the times of a file say
/// whether there was another one. Some kernels count in hundredths of a second.
const SETTLED: Duration = Duration::from_millis(50);

/// How large a file may be to be read into the memory.
const SMALL: u64 = 4 << 20;

/// What tells a file, and a content of it, from another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub is_folder: bool,
    device: u64,
    number: u64,
    mode: u32,
    /// Zeros for a folder: it is another one only if somebody replaces it.
    size: u64,
    changed: (i64, i64),
    touched: (i64, i64),
}

impl Stamp {
    pub fn of(about: &Metadata) -> Self {
        let is_folder = about.is_dir();
        let of_file = |what: (i64, i64)| if is_folder { (0, 0) } else { what };
        Self {
            is_folder,
            device: about.dev(),
            number: about.ino(),
            mode: about.mode() & 0o777,
            size: if is_folder { 0 } else { about.len() },
            changed: of_file((about.mtime(), about.mtime_nsec())),
            touched: of_file((about.ctime(), about.ctime_nsec())),
        }
    }

    pub const fn mode(&self) -> u32 {
        self.mode
    }

    /// Whether another change would have given it other times, if they are
    /// asked for at `now` or later.
    fn is_settled(&self, now: SystemTime) -> bool {
        let is_past = |(seconds, nanos): (i64, i64)| {
            let (Ok(seconds), Ok(nanos)) = (u64::try_from(seconds), u32::try_from(nanos)) else {
                return false;
            };
            let time = UNIX_EPOCH + Duration::new(seconds, nanos);
            now.duration_since(time).is_ok_and(|past| past > SETTLED)
        };
        is_past(self.changed) && is_past(self.touched)
    }
}

/// An open file of the home, as large as it was when it was opened.
pub struct Source {
    file: File,
    stamp: Stamp,
    is_settled: bool,
    /// All of a small file, as it was at one moment, and how much of it was
    /// taken.
    small: Option<io::Cursor<Vec<u8>>>,
}

impl Source {
    /// The file at `path`, `None` if there is none any more, or something else
    /// than a file.
    pub fn open(path: &Path) -> io::Result<Option<Self>> {
        let mut options = OpenOptions::new();
        // A pipe that has just come would wait for somebody who writes.
        let flags = rustix::fs::OFlags::NONBLOCK.bits();
        options
            .read(true)
            .custom_flags(i32::try_from(flags).unwrap_or(0));
        let file = match options.open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let about = file.metadata()?;
        let stamp = Stamp::of(&about);
        let is_settled = stamp.is_settled(SystemTime::now());
        Ok(about.is_file().then_some(Self {
            file,
            stamp,
            is_settled,
            small: None,
        }))
    }

    /// Read a small file, and see whether it was the same for as long as that
    /// took. A large one always is, up to here.
    pub fn is_steady(&mut self) -> io::Result<bool> {
        if self.stamp.size > SMALL {
            return Ok(true);
        }
        let content = self.whole()?;
        let is_steady = content.len() as u64 == self.stamp.size
            && (self.has_not_changed()? || content == self.whole()?);
        self.small = Some(io::Cursor::new(content));
        Ok(is_steady)
    }

    fn whole(&mut self) -> io::Result<Vec<u8>> {
        let mut content = Vec::with_capacity(usize::try_from(self.stamp.size).unwrap_or(0));
        self.file.seek(SeekFrom::Start(0))?;
        (&self.file)
            .take(self.stamp.size)
            .read_to_end(&mut content)?;
        Ok(content)
    }

    fn has_not_changed(&self) -> io::Result<bool> {
        Ok(self.is_settled && Stamp::of(&self.file.metadata()?) == self.stamp)
    }

    /// What it was when it was opened. `None` if a later change may have the
    /// same: then nobody can tell from it that there was none.
    pub fn stamp(&self) -> Option<Stamp> {
        self.is_settled.then_some(self.stamp)
    }

    pub const fn mode(&self) -> u32 {
        self.stamp.mode
    }

    pub const fn size(&self) -> u64 {
        self.stamp.size
    }

    /// When it was changed last, in seconds since 1970.
    pub const fn changed(&self) -> i64 {
        self.stamp.changed.0
    }

    /// Whether what was read, whose sum is `sum`, was the file at one moment.
    pub fn was_steady(&mut self, sum: &Sum) -> io::Result<bool> {
        if self.small.is_some() || self.has_not_changed()? {
            return Ok(true);
        }
        self.file.seek(SeekFrom::Start(0))?;
        let mut again = Sha256::new();
        let read = io::copy(&mut (&self.file).take(self.stamp.size), &mut again)?;
        Ok(read == self.stamp.size && *sum == Sum::from(again.finalize()))
    }
}

impl Read for Source {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match &mut self.small {
            Some(small) => small.read(into),
            None => self.file.read(into),
        }
    }
}
