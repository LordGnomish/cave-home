// SPDX-License-Identifier: Apache-2.0
//! A copy that is being written.

use crate::BackupError;
use crate::contents::{About, Contents, FORMAT, HEAD, HOME, Head, Item, LIST, NAMED};
use crate::key::Lock;
use crate::steady::Source;
use jiff::Timestamp;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::DirBuilder;
use std::io::{self, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use tar::{Builder, EntryType, Header};

/// A part of the home that has files in the data folder and knows best how to
/// copy them.
///
/// Files that are written next to their place and then renamed need no part of
/// their own, nor do logs that only grow: everything in the data folder that no
/// part owns is copied as it is. A database needs one. It must not be read
/// from outside: when a program closes a database file that it has open twice,
/// `SQLite` loses its locks
/// (<https://www.sqlite.org/howtocorrupt.html>, section 2.2).
pub trait Part: Send + Sync {
    /// What it is called in a message: `the history of your home`.
    fn name(&self) -> &str;

    /// The files and folders in the data folder that only this part copies, by
    /// their paths in there. They need not exist.
    fn owns(&self) -> Vec<PathBuf>;

    /// Write a copy that fits together into `into`. The home goes on
    /// meanwhile, and nobody in it is to wait for long.
    ///
    /// # Errors
    /// Those of `into`, and [`BackupError::Part`]. There is no copy of the home
    /// then.
    fn copy(&self, into: &mut Copying<'_>) -> Result<(), BackupError>;
}

/// The copy that a [`Part`] writes its files into. All paths are those in the
/// data folder.
pub struct Copying<'a> {
    archive: Builder<&'a mut dyn Write>,
    /// Where the copy goes, for the messages.
    place: &'a Path,
    scratch: &'a Path,
    made: Timestamp,
    /// What belongs to the copy up to now.
    items: BTreeMap<PathBuf, Item>,
    /// The links that lead nowhere.
    left_out: Vec<PathBuf>,
}

impl Copying<'_> {
    /// Add an empty folder, or say which permissions one has. The folders
    /// above a file need not be added.
    ///
    /// # Errors
    /// The copy cannot be written.
    pub fn folder(&mut self, path: &Path, mode: u32) -> Result<(), BackupError> {
        let mut header = header(EntryType::Directory, mode, 0, self.made.as_second());
        let name = Path::new(HOME).join(path);
        let added = self.archive.append_data(&mut header, name, io::empty());
        added.map_err(|reason| BackupError::writing(self.place, reason))?;
        self.items.insert(
            path.to_owned(),
            Item {
                path: path.to_owned(),
                mode,
                bytes: 0,
                sha256: None,
            },
        );
        Ok(())
    }

    /// Add a file with the next `bytes` bytes of `from`. A file that was added
    /// before is replaced by it.
    ///
    /// # Errors
    /// The copy cannot be written, or `from` has not so much.
    pub fn file(
        &mut self,
        path: &Path,
        mode: u32,
        bytes: u64,
        from: &mut dyn Read,
    ) -> Result<(), BackupError> {
        let read = self.put(path, mode, bytes, self.made.as_second(), from)?;
        read.map_err(|reason| BackupError::Unreadable {
            path: path.to_owned(),
            reason,
        })?;
        Ok(())
    }

    /// A folder for files that a part needs while it copies, a second database
    /// for one. It is in the data folder, for its owner only, and goes when the
    /// copy is done.
    ///
    /// # Errors
    /// It cannot be made.
    pub fn scratch(&self) -> Result<&Path, BackupError> {
        // It was removed before the copy began, so what is there now is that of
        // this copy, unless it is a link.
        let is_there = std::fs::symlink_metadata(self.scratch).is_ok_and(|about| about.is_dir());
        let made = DirBuilder::new().mode(0o700).create(self.scratch);
        match made {
            Ok(()) => Ok(self.scratch),
            Err(_) if is_there => Ok(self.scratch),
            Err(reason) => Err(BackupError::Unreadable {
                path: self.scratch.to_owned(),
                reason,
            }),
        }
    }

    /// Say that something that was added does not belong to the home any more.
    pub(crate) fn take_out(&mut self, path: &Path) {
        self.items.remove(path);
    }

    /// Say what is not in the copy although it belongs to the home.
    pub(crate) fn leave_out(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.left_out.extend(paths);
    }

    /// Add the file `source` as it is now. The answer says whether what was
    /// read is what it was at one moment. If it is not, the file has to be
    /// added again.
    pub(crate) fn add(
        &mut self,
        path: &Path,
        source: &mut Source,
    ) -> Result<io::Result<bool>, BackupError> {
        let (mode, bytes, changed) = (source.mode(), source.size(), source.changed());
        let sum = match self.put(path, mode, bytes, changed, source)? {
            Ok(sum) => sum,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(Ok(false)),
            Err(error) => return Ok(Err(error)),
        };
        Ok(source.was_steady(&sum))
    }

    /// Write a file into the archive. The outer error is that of the archive,
    /// the inner one that of `from`. The archive is good after that one as
    /// well: what is missing are zeros.
    fn put(
        &mut self,
        path: &Path,
        mode: u32,
        bytes: u64,
        changed: i64,
        from: &mut dyn Read,
    ) -> Result<io::Result<Sum>, BackupError> {
        let mut header = header(EntryType::Regular, mode, bytes, changed);
        let mut content = Content {
            from,
            left: bytes,
            sum: Sha256::new(),
            failed: None,
        };
        let name = Path::new(HOME).join(path);
        let added = self.archive.append_data(&mut header, name, &mut content);
        added.map_err(|reason| BackupError::writing(self.place, reason))?;
        if let Some(error) = content.failed {
            return Ok(Err(error));
        }
        let sum: Sum = content.sum.finalize().into();
        self.items.insert(
            path.to_owned(),
            Item {
                path: path.to_owned(),
                mode,
                bytes,
                sha256: Some(hex(&sum)),
            },
        );
        Ok(Ok(sum))
    }
}

/// The names of what is not in the copy, in their order. A name can have signs in
/// it that do something to a screen.
fn left_out(paths: &mut Vec<PathBuf>) -> Vec<String> {
    paths.sort();
    let names = paths.drain(..);
    names
        .map(|path| path.display().to_string().escape_debug().to_string())
        .collect()
}

/// A SHA-256 sum.
pub type Sum = [u8; 32];

/// `sum` as sha256sum(1) writes it.
pub fn hex(sum: &Sum) -> String {
    let mut text = String::with_capacity(64);
    for byte in sum {
        // Writing to a text does not fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// The entry of a file or folder. Who owns it is not said: that is up to the
/// computer on which it is restored.
fn header(kind: EntryType, mode: u32, bytes: u64, changed: i64) -> Header {
    let mut header = Header::new_gnu();
    header.set_entry_type(kind);
    header.set_mode(mode & 0o777);
    header.set_size(bytes);
    header.set_mtime(changed.try_into().unwrap_or(0));
    header.set_uid(0);
    header.set_gid(0);
    header
}

/// Exactly as many bytes as were promised, whatever happens to where they come
/// from: an archive cannot take back that it has said how many come.
struct Content<'a> {
    from: &'a mut dyn Read,
    left: u64,
    sum: Sha256,
    failed: Option<io::Error>,
}

impl Read for Content<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let most = usize::try_from(self.left).unwrap_or(usize::MAX);
        let most = most.min(into.len());
        let into = &mut into[..most];
        if into.is_empty() {
            return Ok(0);
        }
        let mut read = 0;
        while self.failed.is_none() && read == 0 {
            match self.from.read(into) {
                Ok(0) => self.failed = Some(io::ErrorKind::UnexpectedEof.into()),
                Ok(some) => read = some,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => self.failed = Some(error),
            }
        }
        if self.failed.is_some() {
            into.fill(0);
            read = most;
        } else {
            self.sum.update(&into[..read]);
        }
        self.left -= read as u64;
        Ok(read)
    }
}

/// Remembers the first error of what is written to.
struct Noted<'a> {
    out: &'a mut dyn Write,
    error: Option<io::Error>,
}

impl Noted<'_> {
    fn note(&mut self, error: &io::Error) {
        if self.error.is_none() && error.kind() != io::ErrorKind::Interrupted {
            self.error = Some(same(error));
        }
    }
}

impl Write for Noted<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.out.write(bytes);
        written.inspect_err(|error| self.note(error))
    }

    fn flush(&mut self) -> io::Result<()> {
        let flushed = self.out.flush();
        flushed.inspect_err(|error| self.note(error))
    }
}

/// The same error once more.
pub fn same(error: &io::Error) -> io::Error {
    error
        .raw_os_error()
        .map_or_else(|| error.kind().into(), io::Error::from_raw_os_error)
}

/// Where a copy goes and what it says about itself.
pub struct Order<'a> {
    pub about: &'a About,
    pub made: Timestamp,
    /// Each of these keys opens it.
    pub locks: &'a [Lock],
    pub place: &'a Path,
    /// Where [`Copying::scratch`] may be made.
    pub scratch: &'a Path,
}

impl Order<'_> {
    /// Write a copy into `out` with everything that `parts` adds.
    pub fn write(
        &self,
        out: &mut dyn Write,
        parts: impl FnOnce(&mut Copying<'_>) -> Result<(), BackupError>,
    ) -> Result<Contents, BackupError> {
        let mut out = Noted { out, error: None };
        let written = self.write_all(&mut out, parts);
        // What writes into it may have made its own of the error: that the disk
        // is full is then only a word in a text.
        match (written, out.error) {
            (Err(_), Some(reason)) => Err(BackupError::writing(self.place, reason)),
            (written, _) => written,
        }
    }

    fn write_all(
        &self,
        out: &mut dyn Write,
        parts: impl FnOnce(&mut Copying<'_>) -> Result<(), BackupError>,
    ) -> Result<Contents, BackupError> {
        let failed = |reason| BackupError::writing(self.place, reason);
        let keys = self.locks.iter().map(|lock| &lock.0 as &dyn age::Recipient);
        let sealed = age::Encryptor::with_recipients(keys)
            .map_err(|error| failed(io::Error::other(error.to_string())))?;
        let mut sealed = sealed.wrap_output(out).map_err(failed)?;

        let head = Head {
            format: FORMAT,
            program: self.about.program.clone(),
            home: self.about.home.clone(),
            made: self.made,
        };
        let contents = {
            let mut copying = Copying {
                archive: Builder::new(&mut sealed),
                place: self.place,
                scratch: self.scratch,
                made: self.made,
                items: BTreeMap::new(),
                left_out: Vec::new(),
            };
            copying.about(HEAD, &head)?;
            parts(&mut copying)?;
            let mut contents = Contents {
                program: head.program,
                home: head.home,
                made: self.made,
                items: std::mem::take(&mut copying.items).into_values().collect(),
                left_out: left_out(&mut copying.left_out),
                left_out_more: 0,
            };
            contents.left_out_more = contents.left_out.len().saturating_sub(NAMED);
            contents.left_out.truncate(NAMED);
            copying.about(LIST, &contents)?;
            copying.archive.into_inner().map_err(failed)?;
            contents
        };
        sealed.finish().map_err(failed)?;
        Ok(contents)
    }
}

impl Copying<'_> {
    /// Add something about the copy itself, as a text that a person can read.
    fn about(&mut self, name: &str, what: &impl serde::Serialize) -> Result<(), BackupError> {
        let failed = |reason| BackupError::writing(self.place, reason);
        let mut text = serde_json::to_vec_pretty(what).map_err(|error| failed(error.into()))?;
        text.push(b'\n');
        let made = self.made.as_second();
        let mut header = header(EntryType::Regular, 0o600, text.len() as u64, made);
        let added = self.archive.append_data(&mut header, name, &text[..]);
        added.map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::Order;
    use crate::{About, BackupError, RecoveryKey};
    use jiff::Timestamp;
    use rustix::io::Errno;
    use std::io::{self, Read, Write};
    use std::path::Path;

    /// A disk with room for so many bytes, and then an error.
    struct Disk {
        room: usize,
        then: Errno,
    }

    impl Write for Disk {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let taken = bytes.len().min(self.room);
            self.room -= taken;
            if taken == 0 && !bytes.is_empty() {
                return Err(self.then.into());
            }
            Ok(taken)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn write(out: &mut dyn Write, mut from: impl Read) -> Result<(), BackupError> {
        let about = About {
            program: "1.0.0".to_owned(),
            home: "Our home".to_owned(),
        };
        let order = Order {
            about: &about,
            made: Timestamp::UNIX_EPOCH,
            locks: &[RecoveryKey::make().lock()],
            place: Path::new("/stick"),
            scratch: Path::new("/none"),
        };
        let parts = |copying: &mut super::Copying<'_>| {
            copying.file(Path::new("a"), 0o600, 200_000, &mut from)
        };
        order.write(out, parts).map(drop)
    }

    /// Wherever the disk is full, also in the last piece, which is written when
    /// everything has been said. How long a copy is differs by some hundred
    /// bytes, because the encryption begins with something made up.
    #[test]
    fn a_disk_without_room_is_said_wherever_that_is() -> Result<(), BackupError> {
        let mut whole = Vec::new();
        write(&mut whole, io::repeat(1))?;
        let last = whole.len() - 5_000;
        for room in (0..last).step_by(9_973).chain([last]) {
            let result = |then| write(&mut Disk { room, then }, io::repeat(1)).err();
            let full = result(Errno::NOSPC);
            assert!(
                matches!(full, Some(BackupError::Full { .. })),
                "{room}: {full:?}"
            );
            // FAT32 has no files of four gigabytes.
            let large = result(Errno::FBIG);
            assert!(
                matches!(large, Some(BackupError::TooLarge { .. })),
                "{large:?}"
            );
            let away = result(Errno::IO);
            assert!(matches!(away, Some(BackupError::Place { .. })), "{away:?}");
        }
        Ok(())
    }

    /// A part that promises more than it has does not make a copy with a hole.
    #[test]
    fn a_file_that_ends_too_early_is_an_error() {
        let error = write(&mut Vec::new(), io::repeat(1).take(199_999)).err();
        assert!(
            matches!(error, Some(BackupError::Unreadable { .. })),
            "{error:?}"
        );
    }
}
