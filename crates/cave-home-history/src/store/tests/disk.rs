// SPDX-License-Identifier: Apache-2.0
//! A disk in memory on which the power fails when a test wants it to.
//!
//! It promises what a file system promises and no more: what was written is
//! there after a power cut if it was brought to the disk (`sync`), names if
//! the folder was. Of everything after that some is there and some is not, and
//! a write may be there in part.

use super::support::Dice;
use crate::store::disk::{Disk, Input, Output};
use std::collections::BTreeMap;
use std::io::{Error, ErrorKind, Result};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Debug, Clone, Default)]
struct Content {
    /// What is there after a power cut.
    kept: Vec<u8>,
    /// What a reader sees.
    seen: Vec<u8>,
    /// The writes since the last `sync`.
    since: Vec<(usize, Vec<u8>)>,
}

#[derive(Debug, Clone)]
enum Name {
    Is(String, usize),
    IsNot(String),
}

#[derive(Debug, Default)]
struct State {
    files: Vec<Content>,
    kept: BTreeMap<String, usize>,
    seen: BTreeMap<String, usize>,
    /// The changes of names since the folder was last brought to the disk, a
    /// renaming as one of them.
    since: Vec<Vec<Name>>,
    /// Everything that changes something counts, and the power fails in the
    /// middle of this one.
    fails_at: Option<u64>,
    done: Counts,
    is_off: bool,
    /// How many bytes there is room for.
    room: Option<u64>,
    /// Reads and writes of files with this in their name fail.
    broken: Option<String>,
    /// No file gets a name with this in it.
    refused: Option<String>,
}

/// What a disk had to do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub operations: u64,
    pub bytes: u64,
    /// Pages of 4096 bytes that a `sync` had to bring to the disk.
    pub pages: u64,
    pub syncs: u64,
}

#[derive(Debug, Clone, Default)]
pub struct TestDisk(Arc<Mutex<State>>);

fn write(to: &mut Vec<u8>, at: usize, bytes: &[u8]) {
    if to.len() < at + bytes.len() {
        to.resize(at + bytes.len(), 0);
    }
    to[at..at + bytes.len()].copy_from_slice(bytes);
}

fn apply(names: &mut BTreeMap<String, usize>, changes: &[Name]) {
    for change in changes {
        match change {
            Name::Is(name, file) => {
                names.insert(name.clone(), *file);
            }
            Name::IsNot(name) => {
                names.remove(name);
            }
        }
    }
}

fn off() -> Error {
    Error::other("the power is off")
}

impl State {
    /// One more operation. `Ok(false)` says that the power fails in it.
    fn step(&mut self) -> Result<bool> {
        if self.is_off {
            return Err(off());
        }
        self.done.operations += 1;
        self.is_off = self.fails_at == Some(self.done.operations);
        Ok(!self.is_off)
    }

    fn name(&mut self, changes: Vec<Name>) -> Result<()> {
        let goes_on = self.step()?;
        apply(&mut self.seen, &changes);
        self.since.push(changes);
        if goes_on { Ok(()) } else { Err(off()) }
    }

    fn used(&self) -> u64 {
        self.seen
            .values()
            .map(|file| self.files[*file].seen.len() as u64)
            .sum()
    }

    /// The name of `file`, which may be another one than when it was opened.
    fn check_file(&self, file: usize) -> Result<()> {
        let mut names = self.seen.iter().filter(|(_, known)| **known == file);
        names.try_for_each(|(name, _)| self.check(name))
    }

    fn check(&self, name: &str) -> Result<()> {
        match &self.broken {
            Some(broken) if name.contains(broken.as_str()) => {
                Err(Error::other("the disk does not read this"))
            }
            _ => Ok(()),
        }
    }
}

impl TestDisk {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Have the power fail in the operation `number` from now.
    pub fn fail_at(&self, number: u64) {
        let mut state = self.state();
        state.fails_at = Some(state.done.operations + number);
    }

    pub fn is_off(&self) -> bool {
        self.state().is_off
    }

    pub fn counts(&self) -> Counts {
        self.state().done
    }

    /// Have room for so many bytes, or for all there are.
    pub fn set_room(&self, room: Option<u64>) {
        self.state().room = room;
    }

    pub fn used(&self) -> u64 {
        self.state().used()
    }

    pub fn set_broken(&self, name: Option<&str>) {
        self.state().broken = name.map(str::to_owned);
    }

    /// Give no file a name with `name` in it from now on.
    pub fn refuse(&self, name: Option<&str>) {
        self.state().refused = name.map(str::to_owned);
    }

    pub fn names(&self) -> Vec<String> {
        self.state().seen.keys().cloned().collect()
    }

    pub fn content(&self, name: &str) -> Option<Vec<u8>> {
        let state = self.state();
        let file = state.seen.get(name)?;
        Some(state.files[*file].seen.clone())
    }

    /// Put `bytes` in the place of the file `name`, as if they had always
    /// been there.
    pub fn put(&self, name: &str, bytes: &[u8]) {
        let mut state = self.state();
        let file = state.files.len();
        state.files.push(Content {
            kept: bytes.to_vec(),
            seen: bytes.to_vec(),
            since: Vec::new(),
        });
        state.kept.insert(name.to_owned(), file);
        state.seen.insert(name.to_owned(), file);
    }

    /// The disk after the power came back. What was not brought to the disk
    /// is decided by `dice`: all of it is there, nothing of it, or a part.
    pub fn after_power_cut(&self, dice: &mut Dice) -> Self {
        let after = self.state().after_power_cut(dice);
        Self(Arc::new(Mutex::new(after)))
    }
}

impl State {
    fn after_power_cut(&self, dice: &mut Dice) -> Self {
        let luck = dice.below(4);
        let mut names = self.kept.clone();
        for changes in &self.since {
            // Nobody promises that they arrive in their order.
            if luck == 1 || (luck > 1 && dice.once_in(2)) {
                apply(&mut names, changes);
            }
        }
        let files = self.files.iter().map(|file| {
            let mut kept = file.kept.clone();
            for (at, bytes) in &file.since {
                let there = match luck {
                    0 => 0,
                    1 => bytes.len(),
                    _ if dice.once_in(3) => 0,
                    _ if dice.once_in(2) => bytes.len(),
                    _ => dice.index(bytes.len() + 1),
                };
                // The length may be there and the content not.
                if there > 0 || dice.once_in(2) {
                    let end = kept.len().max(at + bytes.len());
                    kept.resize(end, 0);
                }
                write(&mut kept, *at, &bytes[..there]);
            }
            Content {
                seen: kept.clone(),
                kept,
                since: Vec::new(),
            }
        });
        Self {
            files: files.collect(),
            seen: names.clone(),
            kept: names,
            ..Self::default()
        }
    }

    fn list(&self) -> Vec<(String, u64)> {
        let size = |file: &usize| self.files[*file].seen.len() as u64;
        let names = self.seen.iter();
        names
            .map(|(name, file)| (name.clone(), size(file)))
            .collect()
    }

    fn sync_folder(&mut self) -> Result<()> {
        if !self.step()? {
            return Err(off());
        }
        self.kept = self.seen.clone();
        self.since.clear();
        Ok(())
    }

    fn write_at(&mut self, file: usize, at: u64, bytes: &[u8]) -> Result<()> {
        self.check_file(file)?;
        let at = usize::try_from(at).map_err(Error::other)?;
        let grows = (at + bytes.len()).saturating_sub(self.files[file].seen.len()) as u64;
        if self.room.is_some_and(|room| self.used() + grows > room) {
            return Err(ErrorKind::StorageFull.into());
        }
        let goes_on = self.step()?;
        self.done.bytes += bytes.len() as u64;
        let file = &mut self.files[file];
        write(&mut file.seen, at, bytes);
        file.since.push((at, bytes.to_vec()));
        if goes_on { Ok(()) } else { Err(off()) }
    }

    fn sync(&mut self, file: usize) -> Result<()> {
        if !self.step()? {
            return Err(off());
        }
        let file = &mut self.files[file];
        let mut pages: Vec<usize> = Vec::new();
        for (at, bytes) in std::mem::take(&mut file.since) {
            write(&mut file.kept, at, &bytes);
            pages.extend(at / 4096..(at + bytes.len()).div_ceil(4096));
        }
        pages.sort_unstable();
        pages.dedup();
        self.done.pages += pages.len() as u64;
        self.done.syncs += 1;
        Ok(())
    }

    fn read_at(&self, file: usize, at: u64, len: usize) -> Result<Vec<u8>> {
        self.check_file(file)?;
        let at = usize::try_from(at).map_err(Error::other)?;
        let bytes = self.files[file].seen.get(at..at + len);
        bytes
            .map(<[u8]>::to_vec)
            .ok_or_else(|| ErrorKind::UnexpectedEof.into())
    }
}

#[derive(Debug)]
struct Open {
    disk: TestDisk,
    file: usize,
}

impl Disk for TestDisk {
    fn list(&self) -> Result<Vec<(String, u64)>> {
        Ok(self.state().list())
    }

    fn create(&self, name: &str) -> Result<Box<dyn Output>> {
        let mut state = self.state();
        state.check(name)?;
        let file = state.files.len();
        state.files.push(Content::default());
        state.name(vec![Name::Is(name.to_owned(), file)])?;
        drop(state);
        Ok(Box::new(Open {
            disk: self.clone(),
            file,
        }))
    }

    fn open(&self, name: &str) -> Result<Box<dyn Input>> {
        let state = self.state();
        let file = *state.seen.get(name).ok_or(ErrorKind::NotFound)?;
        drop(state);
        Ok(Box::new(Open {
            disk: self.clone(),
            file,
        }))
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        let mut state = self.state();
        let file = *state.seen.get(from).ok_or(ErrorKind::NotFound)?;
        if state.refused.as_ref().is_some_and(|name| to.contains(name)) {
            return Err(Error::other("the disk does not take this name"));
        }
        state.name(vec![
            Name::IsNot(from.to_owned()),
            Name::Is(to.to_owned(), file),
        ])
    }

    fn remove(&self, name: &str) -> Result<()> {
        let mut state = self.state();
        if !state.seen.contains_key(name) {
            return Err(ErrorKind::NotFound.into());
        }
        state.name(vec![Name::IsNot(name.to_owned())])
    }

    fn sync_folder(&self) -> Result<()> {
        self.state().sync_folder()
    }

    fn free(&self) -> Result<u64> {
        let state = self.state();
        Ok(state
            .room
            .map_or(1 << 40, |room| room.saturating_sub(state.used())))
    }
}

impl Output for Open {
    fn write_at(&mut self, at: u64, bytes: &[u8]) -> Result<()> {
        self.disk.state().write_at(self.file, at, bytes)
    }

    fn sync(&mut self) -> Result<()> {
        self.disk.state().sync(self.file)
    }
}

impl Input for Open {
    fn read_at(&self, at: u64, len: usize) -> Result<Vec<u8>> {
        self.disk.state().read_at(self.file, at, len)
    }
}
