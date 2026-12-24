// SPDX-License-Identifier: Apache-2.0
//! A copy that is read, and found whole or not.

use crate::BackupError;
use crate::contents::{Contents, FORMAT, HEAD, HOME, Head, LIST, is_newer};
use crate::copying::{Sum, hex, same};
use crate::key::RecoveryKey;
use age::DecryptError;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use tar::{Archive, Entry, EntryType};

/// The list of a home with a million files has less.
const LONGEST_LIST: u64 = 512 << 20;
const LONGEST_HEAD: u64 = 1 << 20;

/// How every file in the `age` format begins.
const BEGINS: &[u8] = b"age-encryption.org/v1\n";

/// Where the files of a copy go while it is read.
pub trait Sink {
    fn folder(&mut self, path: &Path) -> io::Result<()>;

    /// Take all of `content`. There may have been another file or folder with
    /// this path before, in the place of which this one comes. `changed` is
    /// when it was changed last, in seconds since 1970.
    fn file(&mut self, path: &Path, changed: u64, content: &mut dyn Read) -> io::Result<()>;

    /// It does not belong to the copy after all.
    fn remove(&mut self, path: &Path) -> io::Result<()>;
}

/// Nowhere: the copy is only looked at.
pub struct Nowhere;

impl Sink for Nowhere {
    fn folder(&mut self, _: &Path) -> io::Result<()> {
        Ok(())
    }

    fn file(&mut self, _: &Path, _: u64, content: &mut dyn Read) -> io::Result<()> {
        io::copy(content, &mut io::sink()).map(drop)
    }

    fn remove(&mut self, _: &Path) -> io::Result<()> {
        Ok(())
    }
}

/// Why a copy was not read to its end.
#[derive(Debug)]
pub enum Failed {
    /// Because of the copy.
    Copy(BackupError),
    /// Because of the sink.
    Sink(io::Error),
}

impl From<BackupError> for Failed {
    fn from(error: BackupError) -> Self {
        Self::Copy(error)
    }
}

/// Look whether the copy in `file` is whole and `key` opens it. All of it is
/// read, and nothing is written. `program` is the version of this program.
///
/// # Errors
/// It is not, as a sentence for the person at the hub.
pub fn check(file: &Path, key: &RecoveryKey, program: &str) -> Result<Contents, BackupError> {
    match read(open(file)?, file, key, program, &mut Nowhere) {
        Ok(contents) => Ok(contents),
        Err(Failed::Copy(error)) => Err(error),
        // Nowhere always has room.
        Err(Failed::Sink(reason)) => Err(BackupError::Copy {
            file: file.to_owned(),
            reason,
        }),
    }
}

pub fn open(file: &Path) -> Result<File, BackupError> {
    let failed = |reason| BackupError::Copy {
        file: file.to_owned(),
        reason,
    };
    let opened = File::open(file).map_err(failed)?;
    if opened.metadata().map_err(failed)?.is_dir() {
        return Err(failed(io::ErrorKind::IsADirectory.into()));
    }
    Ok(opened)
}

/// Look whether `file` can be read and begins like a copy, which needs no key.
///
/// # Errors
/// [`BackupError::Copy`] and [`BackupError::NotACopy`].
pub fn look_at(file: &Path) -> Result<(), BackupError> {
    let mut begins = Vec::new();
    let read = open(file)?
        .take(BEGINS.len() as u64)
        .read_to_end(&mut begins);
    read.map_err(|reason| BackupError::Copy {
        file: file.to_owned(),
        reason,
    })?;
    if begins != BEGINS {
        return Err(BackupError::NotACopy {
            file: file.to_owned(),
        });
    }
    Ok(())
}

/// Read the copy `input`, which is called `file` in the messages, into `sink`.
/// Only when this is no error may what is in the sink be used.
pub fn read(
    input: impl Read,
    file: &Path,
    key: &RecoveryKey,
    program: &str,
    sink: &mut dyn Sink,
) -> Result<Contents, Failed> {
    let noted = Noted::default();
    let input = Watched {
        input: BufReader::with_capacity(1 << 16, input),
        noted: noted.clone(),
    };
    let result = read_all(input, file, key, program, sink);
    // Everything that reads makes its own of an error of the disk below.
    match (result, noted.0.take()) {
        (Err(Failed::Copy(_)), Some(reason)) => Err(Failed::Copy(BackupError::Copy {
            file: file.to_owned(),
            reason,
        })),
        (result, _) => result,
    }
}

/// Look whether `key` opens the copy in `file` and this `program` is new enough
/// for it. Only its beginning is read.
///
/// # Errors
/// [`BackupError::Newer`], and what is wrong with the beginning.
pub fn may_read(file: &Path, key: &RecoveryKey, program: &str) -> Result<(), BackupError> {
    let mut archive = Archive::new(unlocked(BufReader::new(open(file)?), file, key)?);
    let damaged = || BackupError::Damaged {
        file: file.to_owned(),
    };
    let first = archive.entries().map_err(|_| damaged())?.next();
    let mut first = first.ok_or_else(damaged)?.map_err(|_| damaged())?;
    head_of(&mut first, file, program).map(drop)
}

/// What is behind the lock of the copy `input`.
fn unlocked(input: impl BufRead, file: &Path, key: &RecoveryKey) -> Result<impl Read, BackupError> {
    let opened = age::Decryptor::new_buffered(input)
        .and_then(|sealed| sealed.decrypt(std::iter::once(key.identity() as &dyn age::Identity)));
    opened.map_err(|error| match error {
        DecryptError::NoMatchingKeys => BackupError::WrongKey,
        DecryptError::InvalidHeader | DecryptError::UnknownFormat | DecryptError::Io(_) => {
            BackupError::NotACopy {
                file: file.to_owned(),
            }
        }
        _ => BackupError::Damaged {
            file: file.to_owned(),
        },
    })
}

/// The beginning of the copy `file`, which is its first `entry`, if `program` is
/// new enough for the rest.
fn head_of(
    entry: &mut Entry<'_, impl Read>,
    file: &Path,
    program: &str,
) -> Result<Head, BackupError> {
    let damaged = || BackupError::Damaged {
        file: file.to_owned(),
    };
    if entry.path().map_err(|_| damaged())? != Path::new(HEAD) {
        return Err(damaged());
    }
    let head: Head = parsed(entry, LONGEST_HEAD).ok_or_else(damaged)?;
    if head.format > FORMAT || is_newer(&head.program, program) {
        return Err(BackupError::Newer {
            file: file.to_owned(),
            theirs: head.program,
            ours: program.to_owned(),
        });
    }
    Ok(head)
}

fn read_all(
    input: impl Read,
    file: &Path,
    key: &RecoveryKey,
    program: &str,
    sink: &mut dyn Sink,
) -> Result<Contents, Failed> {
    let damaged = || BackupError::Damaged {
        file: file.to_owned(),
    };
    let mut archive = Archive::new(unlocked(BufReader::new(input), file, key)?);
    let mut head: Option<Head> = None;
    let mut found = BTreeMap::new();
    let mut contents: Option<Contents> = None;
    for entry in archive.entries().map_err(|_| damaged())? {
        let mut entry = entry.map_err(|_| damaged())?;
        let path = entry.path().map_err(|_| damaged())?.into_owned();
        // The list is the end.
        if contents.is_some() {
            return Err(damaged().into());
        }
        if head.is_none() {
            head = Some(head_of(&mut entry, file, program)?);
        } else if path == Path::new(LIST) {
            contents = Some(parsed(&mut entry, LONGEST_LIST).ok_or_else(damaged)?);
        } else {
            let path = place_of(&path).ok_or_else(damaged)?;
            let sum = take(&mut entry, &path, sink, &damaged)?;
            found.insert(path, sum);
        }
    }
    let contents = contents.ok_or_else(damaged)?;
    // Only at its very end does the encryption say that nothing was cut off.
    let mut rest = archive.into_inner();
    let mut bytes = [0; 4096];
    loop {
        match rest.read(&mut bytes) {
            Ok(0) => break,
            Ok(read) if bytes[..read].iter().all(|byte| *byte == 0) => {}
            _ => return Err(damaged().into()),
        }
    }
    for item in &contents.items {
        let sum = found.remove(&item.path).ok_or_else(damaged)?;
        let listed = item.sha256.as_ref().map(|sum| (item.bytes, sum.as_str()));
        if sum.as_ref().map(|(bytes, sum)| (*bytes, sum.as_str())) != listed {
            return Err(damaged().into());
        }
    }
    // What is left has gone from the home while the copy was made. A folder
    // comes after what is in it.
    for path in found.keys().rev() {
        sink.remove(path).map_err(Failed::Sink)?;
    }
    Ok(contents)
}

/// Give a file or folder to `sink`. Returns the size and sum of a file.
fn take(
    entry: &mut Entry<'_, impl Read>,
    path: &Path,
    sink: &mut dyn Sink,
    damaged: &dyn Fn() -> BackupError,
) -> Result<Option<(u64, String)>, Failed> {
    match entry.header().entry_type() {
        EntryType::Directory => {
            sink.folder(path).map_err(Failed::Sink)?;
            Ok(None)
        }
        EntryType::Regular => {
            let changed = entry.header().mtime().map_err(|_| damaged())?;
            let expected = entry.size();
            let mut content = Summed {
                input: entry,
                bytes: 0,
                sum: Sha256::new(),
                has_failed: false,
            };
            let taken = sink.file(path, changed, &mut content);
            if content.has_failed || (taken.is_ok() && content.bytes != expected) {
                return Err(damaged().into());
            }
            taken.map_err(Failed::Sink)?;
            Ok(Some((
                content.bytes,
                hex(&Sum::from(content.sum.finalize())),
            )))
        }
        _ => Err(damaged().into()),
    }
}

/// The path in the data folder of the entry at `path`, if it is one in there
/// and not somewhere else on the disk.
fn place_of(path: &Path) -> Option<PathBuf> {
    let path = path.strip_prefix(HOME).ok()?;
    let is_inside = path
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    (is_inside && path != Path::new("")).then(|| path.components().collect())
}

/// What a file about the copy itself says.
fn parsed<T: serde::de::DeserializeOwned>(entry: &mut impl Read, longest: u64) -> Option<T> {
    serde_json::from_reader(BufReader::new(entry.take(longest))).ok()
}

/// The first error of what is read below everything else.
#[derive(Clone, Default)]
struct Noted(Rc<RefCell<Option<io::Error>>>);

struct Watched<R> {
    input: R,
    noted: Noted,
}

impl<R: Read> Read for Watched<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.input.read(into).inspect_err(|error| {
            if error.kind() != io::ErrorKind::Interrupted {
                self.noted.0.borrow_mut().get_or_insert(same(error));
            }
        })
    }
}

/// Counts and sums up what goes through it.
struct Summed<R> {
    input: R,
    bytes: u64,
    sum: Sha256,
    has_failed: bool,
}

impl<R: Read> Read for Summed<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match self.input.read(into) {
            Ok(read) => {
                self.sum.update(&into[..read]);
                self.bytes += read as u64;
                Ok(read)
            }
            Err(error) => {
                self.has_failed |= error.kind() != io::ErrorKind::Interrupted;
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Failed, Nowhere, Sink, place_of, read};
    use crate::copying::{Copying, Order};
    use crate::{About, BackupError, RecoveryKey};
    use std::collections::BTreeMap;
    use std::io::{self, Read, Write};
    use std::path::{Path, PathBuf};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_path_that_leads_out_of_the_home_is_none() {
        for (path, expected) in [
            ("home/a/b", Some("a/b")),
            ("home/./a", Some("a")),
            ("home", None),
            ("home/", None),
            ("home/../a", None),
            ("home/a/../../b", None),
            ("/home/a", None),
            ("away/a", None),
            ("homes/a", None),
        ] {
            assert_eq!(place_of(Path::new(path)), expected.map(PathBuf::from));
        }
    }

    fn about() -> About {
        About {
            program: "1.0.0".to_owned(),
            home: "Our home".to_owned(),
        }
    }

    /// The copy that `parts` make.
    fn copy_of(
        key: &RecoveryKey,
        parts: impl FnOnce(&mut Copying<'_>) -> Result<(), BackupError>,
    ) -> Result<Vec<u8>, BackupError> {
        let order = Order {
            about: &about(),
            made: jiff::Timestamp::UNIX_EPOCH,
            locks: &[key.lock()],
            place: Path::new("/stick"),
            scratch: Path::new("/none"),
        };
        let mut copy = Vec::new();
        order.write(&mut copy, parts)?;
        Ok(copy)
    }

    /// Remembers what it has at the end.
    #[derive(Default)]
    struct Kept(BTreeMap<PathBuf, Vec<u8>>);

    impl Sink for Kept {
        fn folder(&mut self, path: &Path) -> io::Result<()> {
            self.0.insert(path.to_owned(), Vec::new());
            Ok(())
        }

        fn file(&mut self, path: &Path, _: u64, content: &mut dyn Read) -> io::Result<()> {
            let mut kept = Vec::new();
            content.read_to_end(&mut kept)?;
            self.0.insert(path.to_owned(), kept);
            Ok(())
        }

        fn remove(&mut self, path: &Path) -> io::Result<()> {
            self.0.remove(path);
            Ok(())
        }
    }

    /// A file was copied, then it was another one, and one has gone.
    #[test]
    fn the_last_of_several_counts_and_what_has_gone_is_not_there() -> TestResult {
        let key = RecoveryKey::make();
        let copy = copy_of(&key, |copying| {
            copying.file(Path::new("a"), 0o600, 3, &mut &b"old"[..])?;
            copying.file(Path::new("gone"), 0o600, 3, &mut &b"old"[..])?;
            copying.file(Path::new("a"), 0o600, 5, &mut &b"newer"[..])?;
            copying.take_out(Path::new("gone"));
            Ok(())
        })?;
        let mut kept = Kept::default();
        let contents = read(&copy[..], Path::new("copy"), &key, "1.0.0", &mut kept);
        let contents = contents.map_err(|error| format!("{error:?}"))?;
        assert_eq!(contents.bytes(), 5);
        assert_eq!(kept.0, BTreeMap::from([("a".into(), b"newer".to_vec())]));
        Ok(())
    }

    /// Lock `archive` as it is.
    fn locked(key: &RecoveryKey, archive: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let lock = key.lock();
        let keys = std::iter::once(&lock.0 as &dyn age::Recipient);
        let mut copy = Vec::new();
        let mut sealed = age::Encryptor::with_recipients(keys)?.wrap_output(&mut copy)?;
        sealed.write_all(archive)?;
        sealed.finish()?;
        Ok(copy)
    }

    fn opened(key: &RecoveryKey, copy: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let sealed = age::Decryptor::new(copy)?;
        let mut archive = Vec::new();
        sealed
            .decrypt(std::iter::once(key.identity() as &dyn age::Identity))?
            .read_to_end(&mut archive)?;
        Ok(archive)
    }

    fn is_damaged(key: &RecoveryKey, copy: &[u8]) -> bool {
        let result = read(copy, Path::new("copy"), key, "1.0.0", &mut Nowhere);
        matches!(result, Err(Failed::Copy(BackupError::Damaged { .. })))
    }

    /// The disk of the hub, or its memory, had a wrong bit while the copy was
    /// made: the lock is whole, and what is behind it is not.
    #[test]
    fn a_file_that_is_not_what_the_list_says_is_damage() -> TestResult {
        let key = RecoveryKey::make();
        let copy = copy_of(&key, |copying| {
            copying.file(Path::new("a"), 0o600, 9, &mut &b"the lamps"[..])
        })?;
        let archive = opened(&key, &copy)?;
        assert!(!is_damaged(&key, &locked(&key, &archive)?));
        let at = archive.windows(9).position(|some| some == b"the lamps");
        let mut wrong = archive;
        wrong[at.ok_or("no lamps")?] ^= 1;
        assert!(is_damaged(&key, &locked(&key, &wrong)?));
        Ok(())
    }

    /// Everything that has a name is there, and only the end of the encryption
    /// is missing. Somebody who cuts that off could have cut off more.
    #[test]
    fn an_end_that_is_missing_is_damage_even_if_nothing_was_in_it() -> TestResult {
        let key = RecoveryKey::make();
        let copy = copy_of(&key, |copying| copying.folder(Path::new("a"), 0o700))?;
        let mut archive = opened(&key, &copy)?;
        archive.resize(4 * 65_536, 0);
        let copy = locked(&key, &archive)?;
        assert!(!is_damaged(&key, &copy));
        assert!(is_damaged(&key, &copy[..copy.len() - 65_536 - 16]));
        archive[3 * 65_536] = 1;
        assert!(is_damaged(&key, &locked(&key, &archive)?));
        Ok(())
    }

    /// Gives what it has, and then an error like that of a stick that is pulled
    /// out.
    struct PulledOut<'a>(&'a [u8]);

    impl Read for PulledOut<'_> {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            match self.0.read(into) {
                Ok(0) => Err(rustix::io::Errno::IO.into()),
                other => other,
            }
        }
    }

    /// The copy may be fine, so nobody is to throw it away.
    #[test]
    fn a_disk_that_cannot_be_read_is_no_damaged_copy() -> Result<(), BackupError> {
        let key = RecoveryKey::make();
        let copy = copy_of(&key, |copying| {
            copying.file(Path::new("a"), 0o600, 200_000, &mut io::repeat(1))
        })?;
        for len in [0, 100, 1_000, 100_000, copy.len()] {
            let input = PulledOut(&copy[..len]);
            let result = read(input, Path::new("copy"), &key, "1.0.0", &mut Nowhere);
            let is_the_disk = matches!(result, Err(Failed::Copy(BackupError::Copy { .. })));
            assert!(is_the_disk, "{len}: {result:?}");
        }
        Ok(())
    }
}
