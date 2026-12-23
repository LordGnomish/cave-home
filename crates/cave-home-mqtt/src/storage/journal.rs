// SPDX-License-Identifier: Apache-2.0
//! The file: what has changed is written behind what is there.
//!
//! What belongs together ends with a mark ([`Body::Commit`]), and only what has
//! one behind it is read. So whenever the power fails there is the state before
//! or the one after, whatever has become of the bytes that were being written:
//! the disk may have some of them, none, or others.
//!
//! A value that has not changed is not written again. What has been replaced
//! stays in the file until that is more than half of it; then everything there
//! is goes into a new file, which takes the place of the old one when it is on
//! disk ([`Disk::replace`]).
//!
//! After an error nobody knows what is in the file. It is left as it is, which
//! is good up to its last mark, and the next attempt begins a new one. Only when
//! there is no room for a new one, the old one is as it was, and goes on.

use super::record::{
    self, Body, FRONT, HEAD, MARK, VERSION, key_and_value, put_record, session_keys, session_of,
    version_in,
};
use super::{Disk, Found, InUse, StorageError};
use crate::broker::kept::{Change, Kept};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read};
use std::mem;

/// So much that is not needed any more may be in the file on top of as much as
/// is needed, before a new one is begun: 4 MiB. With only a little that is
/// needed the file would be written anew all the time otherwise.
pub(super) const SPARE: u64 = 4 << 20;

/// So much is collected before it is given to the disk, unless it is all.
const AT_ONCE: usize = 1 << 20;

/// What the file has for a key.
struct Entry {
    /// Of the value.
    hash: u64,
    /// Of the record.
    bytes: u64,
}

/// What is in a file, without the values.
#[derive(Default)]
struct Index {
    entries: BTreeMap<Vec<u8>, Entry>,
    /// The sum of [`Entry::bytes`].
    bytes: u64,
    hasher: RandomState,
}

impl Index {
    /// `key` has `value`, in a record of `bytes`.
    fn put(&mut self, key: Vec<u8>, value: &[u8], bytes: u64) {
        let hash = self.hasher.hash_one(value);
        self.bytes += bytes;
        if let Some(before) = self.entries.insert(key, Entry { hash, bytes }) {
            self.bytes -= before.bytes;
        }
    }

    /// Whether `key` has `value`: two different ones are taken for the same once
    /// in 2^64.
    fn has(&self, key: &[u8], value: &[u8]) -> bool {
        let entry = self.entries.get(key);
        entry.is_some_and(|entry| entry.hash == self.hasher.hash_one(value))
    }

    /// `key` has no value any more. Returns whether it had one.
    fn remove(&mut self, key: &[u8]) -> bool {
        let entry = self.entries.remove(key);
        self.bytes -= entry.as_ref().map_or(0, |entry| entry.bytes);
        entry.is_some()
    }

    /// The session of `client_id` is gone. Returns whether there was one.
    fn end(&mut self, client_id: &str) -> bool {
        let mut gone = Vec::new();
        for begin in session_keys(client_id) {
            let from_there = self.entries.range(begin.clone()..);
            let of_it = from_there.take_while(|(key, _)| key.starts_with(&begin));
            gone.extend(of_it.map(|(key, _)| key.clone()));
        }
        for key in &gone {
            self.remove(key);
        }
        !gone.is_empty()
    }
}

/// Where the next changes go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goes {
    /// Behind what is in the file.
    Behind,
    /// Into a new file, which has not been begun yet.
    Anew,
    /// Into the new file that has been begun.
    IntoNew,
}

/// The file, and what is known of it.
pub(super) struct Journal {
    disk: Box<dyn Disk>,
    index: Index,
    /// The length of the file.
    size: u64,
    /// Records that have not been given to the disk yet.
    buffer: Vec<u8>,
    goes: Goes,
    /// Something has been written behind the last mark.
    is_open: bool,
    /// What the last mark says ([`Kept::stopped`]).
    stopped: bool,
    /// The file is whole, and `index` and `size` are those of it, or `old`.
    is_whole: bool,
    /// The same of the file that is there while a new one is written, if that is
    /// whole.
    old: Option<(Index, u64)>,
    /// While everything there is goes behind what is in the file: the keys that
    /// have been named. The others are gone.
    named: Option<BTreeSet<Vec<u8>>>,
    /// There was no room for a new file. It is not tried again before the old one
    /// has this length.
    again_at: u64,
}

impl Journal {
    /// Read the file `disk` has, if there is one.
    ///
    /// # Errors
    /// [`StorageError::Newer`]. The file is left alone then. A file that cannot
    /// be read is no error: it is put aside, and the journal begins a new one.
    pub(super) fn open(mut disk: Box<dyn Disk>) -> Result<(Self, Kept, Found), StorageError> {
        if let Err(InUse { by }) = disk.claim() {
            let folder = disk.folder();
            return Err(StorageError::InUse { folder, by });
        }
        let mut read = read_from(&mut *disk);
        if matches!(read, Err(Unreadable::Disk(_))) {
            // That says nothing about the file, and may be over.
            read = read_from(&mut *disk);
        }
        let (reader, found) = match read {
            Ok((reader, Found::Damaged { .. })) => {
                let kept_as = disk.keep().ok();
                (reader, Found::Damaged { kept_as })
            }
            Ok(read) => read,
            Err(Unreadable::Newer(version)) => {
                return Err(StorageError::Newer {
                    file: disk.name(),
                    version,
                });
            }
            Err(Unreadable::Disk(error) | Unreadable::Damaged(error)) => {
                // If it cannot be moved either, it is replaced when a new file
                // can be written.
                let kept_as = disk.set_aside().ok();
                (Reader::default(), Found::Unreadable { error, kept_as })
            }
        };
        let is_whole = matches!(found, Found::Whole);
        let journal = Self {
            disk,
            size: reader.size,
            index: reader.index,
            buffer: Vec::new(),
            goes: if is_whole { Goes::Behind } else { Goes::Anew },
            is_open: false,
            stopped: reader.kept.stopped,
            is_whole,
            old: None,
            named: None,
            again_at: 0,
        };
        Ok((journal, reader.kept, found))
    }

    /// Have the file for oneself, if that is not so already.
    pub(super) fn claim(&mut self) -> io::Result<()> {
        let claimed = self.disk.claim();
        claimed.map_err(|_| io::Error::other("another program uses the file"))
    }

    /// Let others have the file.
    pub(super) fn release(&mut self) {
        self.disk.release();
    }

    /// How the file is called.
    pub(super) fn name(&self) -> String {
        self.disk.name()
    }

    /// Whether the next changes have to be everything there is: they go into a
    /// new file.
    ///
    /// That is so when much of what is in the file is not needed any more, and
    /// earlier when there would soon be no room for a new one next to it.
    pub(super) fn wants_all(&self) -> bool {
        if self.goes == Goes::Anew {
            return true;
        }
        let needed = self.index.bytes;
        if self.size <= needed + SPARE || self.size < self.again_at {
            return false;
        }
        let is_too_long = self.size > 2 * needed + SPARE;
        self.disk.room().map_or(is_too_long, |room| {
            room >= needed && (is_too_long || room < needed + SPARE)
        })
    }

    /// Have the next changes go into a new file.
    pub(super) const fn begin_anew(&mut self) {
        self.goes = Goes::Anew;
    }

    /// Something has gone wrong: nothing is known of the file.
    pub(super) fn is_lost(&mut self) {
        self.goes = Goes::Anew;
        self.is_open = false;
        self.buffer = Vec::new();
        self.index = Index::default();
        self.size = 0;
        self.is_whole = false;
        self.old = None;
        self.named = None;
        self.again_at = 0;
    }

    /// Whether a new file has not found room, which `error` says, and what is
    /// written next goes behind what is in the old one after all. It has to be
    /// everything there is, up to the next [`Self::commit`].
    pub(super) fn goes_on_with_the_old(&mut self, error: &io::Error) -> bool {
        use io::ErrorKind::{QuotaExceeded, StorageFull};
        if !matches!(error.kind(), StorageFull | QuotaExceeded) {
            return false;
        }
        let Some((index, size)) = self.old.take() else {
            return false;
        };
        self.index = index;
        self.size = size;
        self.buffer = Vec::new();
        self.goes = Goes::Behind;
        self.is_open = false;
        self.named = Some(BTreeSet::new());
        self.again_at = size + SPARE;
        true
    }

    /// Write `changes`. They hold when [`Self::commit`] has returned.
    ///
    /// # Errors
    /// Those of the disk. Call [`Self::is_lost`] then.
    pub(super) fn write(&mut self, changes: &[Change]) -> io::Result<()> {
        if self.goes == Goes::Anew {
            let index = mem::take(&mut self.index);
            self.old = self.is_whole.then_some((index, self.size));
            self.disk.begin()?;
            self.goes = Goes::IntoNew;
            self.is_open = true;
            self.buffer = record::head().to_vec();
            self.size = HEAD as u64;
        }
        for change in changes {
            self.put(change);
            if self.buffer.len() >= AT_ONCE {
                self.flush()?;
            }
        }
        Ok(())
    }

    fn put(&mut self, change: &Change) {
        let body = if let Change::Ended { client_id } = change {
            if !self.index.end(client_id) {
                return;
            }
            Body::Ended { client_id }.encode()
        } else {
            // What has come in a packet fits into a record. Should something
            // not, the others do not go without a place because of it.
            let Ok((key, value)) = key_and_value(change) else {
                return;
            };
            let Some(value) = value else {
                if !self.index.remove(&key) {
                    return;
                }
                self.record(&Body::Remove { key: &key }.encode());
                return;
            };
            if let Some(named) = &mut self.named {
                named.insert(key.clone());
            }
            if self.index.has(&key, &value) {
                return;
            }
            let value = &value[..];
            let body = Body::Put { key: &key, value }.encode();
            let bytes = (FRONT + body.len()) as u64;
            self.index.put(key, value, bytes);
            body
        };
        self.record(&body);
    }

    /// Whatever has not been named is gone.
    fn remove_the_others(&mut self) {
        let Some(named) = self.named.take() else {
            return;
        };
        let others = |index: &Index| -> Vec<Vec<u8>> {
            let keys = index.entries.keys();
            keys.filter(|key| !named.contains(*key)).cloned().collect()
        };
        for key in others(&self.index) {
            if let Some(client_id) = session_of(&key) {
                self.index.end(&client_id);
                let client_id = &client_id;
                self.record(&Body::Ended { client_id }.encode());
            }
        }
        for key in others(&self.index) {
            self.index.remove(&key);
            self.record(&Body::Remove { key: &key }.encode());
        }
    }

    fn record(&mut self, body: &[u8]) {
        self.size += put_record(body, &mut self.buffer) as u64;
        self.is_open = true;
    }

    /// Give the disk what has been collected.
    fn flush(&mut self) -> io::Result<()> {
        let bytes = mem::take(&mut self.buffer);
        if self.goes == Goes::IntoNew {
            self.disk.add(&bytes)
        } else {
            self.disk.append(&bytes)
        }
    }

    /// Everything that has been written holds from now on, at `written` by the
    /// calendar. Nothing is written when nothing has changed. Returns whether
    /// something has been.
    ///
    /// # Errors
    /// Those of the disk. Call [`Self::is_lost`] then.
    pub(super) fn commit(&mut self, written: u64, stopped: bool) -> io::Result<bool> {
        self.remove_the_others();
        if !self.is_open && self.stopped == stopped {
            return Ok(false);
        }
        self.record(&Body::Commit { written, stopped }.encode());
        self.flush()?;
        if self.goes == Goes::IntoNew {
            self.disk.replace()?;
            self.goes = Goes::Behind;
            self.again_at = 0;
        }
        self.is_whole = true;
        self.old = None;
        self.is_open = false;
        self.stopped = stopped;
        Ok(true)
    }
}

/// Why there is nothing to be had from a file.
enum Unreadable {
    Newer(u16),
    /// The disk has not given it.
    Disk(io::Error),
    /// It is not one of these files, or its first bytes are damaged.
    Damaged(io::Error),
}

impl From<io::Error> for Unreadable {
    fn from(error: io::Error) -> Self {
        Self::Disk(error)
    }
}

/// Read the file `disk` has.
fn read_from(disk: &mut dyn Disk) -> Result<(Reader, Found), Unreadable> {
    let Some(file) = disk.read()? else {
        return Ok((Reader::default(), Found::Nothing));
    };
    Reader::read(file)
}

/// What has been read of a file.
#[derive(Default)]
struct Reader {
    kept: Kept,
    index: Index,
    size: u64,
}

impl Reader {
    fn read(file: Box<dyn Read + '_>) -> Result<(Self, Found), Unreadable> {
        let mut file = io::BufReader::with_capacity(1 << 16, file);
        let mut head = [0; HEAD];
        let read = file.read_exact(&mut head);
        let version = match read {
            Ok(()) => version_in(&head),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => None,
            Err(error) => return Err(error.into()),
        };
        match version {
            Some(VERSION) => {}
            Some(version) if version > VERSION => return Err(Unreadable::Newer(version)),
            _ => {
                let error = io::Error::new(io::ErrorKind::InvalidData, "the file is damaged");
                return Err(Unreadable::Damaged(error));
            }
        }
        let mut reader = Self {
            size: HEAD as u64,
            ..Self::default()
        };
        let found = reader.records(&mut file)?;
        Ok((reader, found))
    }

    /// Read records up to the end, or up to one that is damaged. What is read
    /// counts from mark to mark.
    ///
    /// # Errors
    /// Those of the disk.
    fn records(&mut self, file: &mut impl Read) -> io::Result<Found> {
        let mut open: Vec<(Vec<u8>, u64)> = Vec::new();
        let mut size = self.size;
        let mut body = Vec::new();
        let is_whole = loop {
            match next_record(file, &mut body)? {
                Next::Record => {}
                Next::End => break open.is_empty(),
                Next::Damaged(front) => {
                    // Its length may be what is damaged, and the next ones in it.
                    let read = [&front[..], &body].concat();
                    if has_mark(&mut read.chain(file))? {
                        return Ok(Found::Damaged { kept_as: None });
                    }
                    break false;
                }
            }
            let bytes = (FRONT + body.len()) as u64;
            size += bytes;
            match Body::decode(&body) {
                Some(Body::Commit { written, stopped }) => {
                    for (body, bytes) in mem::take(&mut open) {
                        self.apply(&body, bytes);
                    }
                    self.kept.written = written;
                    self.kept.stopped = stopped;
                    self.size = size;
                }
                Some(_) => open.push((mem::take(&mut body), bytes)),
                None => break false,
            }
        };
        // Not even the first mark is there.
        let has_mark = self.size > HEAD as u64;
        Ok(if is_whole && has_mark {
            Found::Whole
        } else {
            Found::CutOff
        })
    }

    fn apply(&mut self, body: &[u8], bytes: u64) {
        let Some(body) = Body::decode(body) else {
            return;
        };
        // One that has passed its checksum and still cannot be read has been
        // written like this; there is nothing to be done about it.
        let Some(change) = body.change() else {
            return;
        };
        match body {
            Body::Put { key, value } => self.index.put(key.to_vec(), value, bytes),
            Body::Remove { key } => {
                self.index.remove(key);
            }
            Body::Ended { client_id } => {
                self.index.end(client_id);
            }
            Body::Commit { .. } => {}
        }
        self.kept.apply(change);
    }
}

/// What comes next in a file.
enum Next {
    /// A record.
    Record,
    /// Nothing.
    End,
    /// Something that is damaged or not whole, with the first bytes of it. The
    /// others are where the record would be.
    Damaged(Vec<u8>),
}

/// Read the next record into `body`.
///
/// # Errors
/// Those of the disk.
fn next_record(file: &mut impl Read, body: &mut Vec<u8>) -> io::Result<Next> {
    let mut front = Vec::with_capacity(FRONT);
    body.clear();
    file.take(FRONT as u64).read_to_end(&mut front)?;
    if front.is_empty() {
        return Ok(Next::End);
    }
    let Some((length, crc)) = front.split_first_chunk::<4>() else {
        return Ok(Next::Damaged(front));
    };
    // The buffer grows with what is there and not with what a damaged length
    // says.
    let wanted = u32::from_be_bytes(*length);
    file.take(u64::from(wanted)).read_to_end(body)?;
    let is_whole = u32::try_from(body.len()) == Ok(wanted);
    if is_whole && record::crc32(&[length, body]).to_be_bytes() == crc {
        Ok(Next::Record)
    } else {
        Ok(Next::Damaged(front))
    }
}

/// Whether there is a mark in `file`, wherever it begins.
///
/// What a power cut has caught has none behind it: that is written last.
///
/// # Errors
/// Those of the disk.
fn has_mark(file: &mut impl Read) -> io::Result<bool> {
    let mut bytes = Vec::new();
    loop {
        let read = file.take(1 << 16).read_to_end(&mut bytes)?;
        if bytes.windows(MARK).any(record::is_mark) {
            return Ok(true);
        }
        if read == 0 {
            return Ok(false);
        }
        // One may have begun at the end.
        let done = bytes.len().saturating_sub(MARK - 1);
        bytes.drain(..done);
    }
}

#[cfg(test)]
mod tests {
    use super::{Body, MARK, has_mark, put_record};
    use std::io;

    /// The bytes are looked at in pieces of 64 KiB, and a mark can lie on two of
    /// them.
    #[test]
    fn a_mark_is_found_wherever_it_begins() -> io::Result<()> {
        let mut mark = Vec::new();
        let body = Body::Commit {
            written: 7,
            stopped: false,
        };
        assert_eq!(put_record(&body.encode(), &mut mark), MARK);
        for piece in [1 << 16, 2 << 16] {
            for place in piece - MARK - 1..piece + 2 {
                let mut file = vec![0x5a; place];
                file.extend_from_slice(&mark);
                assert!(has_mark(&mut &file[..])?, "{place}");
                // Not when it is not whole.
                file.pop();
                assert!(!has_mark(&mut &file[..])?, "{place}");
            }
        }
        Ok(())
    }
}
