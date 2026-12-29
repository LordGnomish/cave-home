// SPDX-License-Identifier: Apache-2.0
//! The last good content of a calendar from the internet, on the disk of the
//! home. A home that starts without internet has its calendars all the same.
//!
//! There are two files for each calendar, which only the home can read:
//! `bins.ics` as the server has sent it, and `bins.json` with what the server
//! has said about it. The address is in neither of them.

use super::address::{Address, mark};
use super::fetch::Marks;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The folder below that of the home.
const FOLDER: &str = "calendars-kept";

/// The one of the calendars that nobody else keeps. Nothing here deletes them.
const OWN: &str = "calendars";

/// Where the calendars of a home are kept. A clone is the same place.
#[derive(Debug, Clone)]
pub struct Shelf {
    folder: PathBuf,
    /// That of the calendars that the home keeps itself.
    own: PathBuf,
    /// Whether something is put there still. Held while it is.
    is_open: Arc<Mutex<bool>>,
}

/// What was kept.
#[derive(Debug)]
pub struct Kept {
    pub bytes: Vec<u8>,
    /// None if this may not be what the server has said them about.
    pub marks: Marks,
    /// When the server was asked last, as a second of its own.
    pub asked: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct Note {
    /// The marks of the address and of the content, which do not say them.
    address: String,
    content: String,
    #[serde(flatten)]
    marks: Marks,
    asked: i64,
}

impl Shelf {
    pub fn below(folder: &Path) -> Self {
        Self {
            folder: folder.join(FOLDER),
            own: folder.join(OWN),
            is_open: Arc::new(Mutex::new(true)),
        }
    }

    /// Wait until what is being put there is there. Nothing is afterwards:
    /// another home may have the folder.
    pub fn close(&self) {
        *self.is_open.lock() = false;
    }

    /// The file of the calendar `id` that the home keeps itself.
    pub fn own(&self, id: &str) -> PathBuf {
        self.own.join(format!("{id}.ics"))
    }

    /// Make something else of that file, in which `change` finds what was in it.
    /// `None` if this has closed. Nobody else writes there meanwhile.
    ///
    /// # Errors
    /// Those of `change`, and of the disk. The file is as it was then.
    pub fn change_own<T, E: From<io::Error>>(
        &self,
        id: &str,
        change: impl FnOnce(Option<Vec<u8>>) -> Result<(Vec<u8>, T), E>,
    ) -> Result<Option<T>, E> {
        let is_open = self.is_open.lock();
        if !*is_open {
            return Ok(None);
        }
        let file = self.own(id);
        let before = match fs::read(&file) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let (after, made) = change(before)?;
        cave_home_files::create_folder(&self.own)?;
        write(&file, &after)?;
        drop(is_open);
        Ok(Some(made))
    }

    fn calendar(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.ics"))
    }

    fn note(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.json"))
    }

    /// What was kept of the calendar `id`, if it was at `address`.
    pub fn take(&self, id: &str, address: &Address) -> Option<Kept> {
        let note = fs::read(self.note(id)).ok()?;
        let note: Note = serde_json::from_slice(&note).ok()?;
        let bytes = fs::read(self.calendar(id)).ok()?;
        if note.address != address.mark() {
            return None;
        }
        let is_whole = note.content == mark(&bytes);
        Some(Kept {
            marks: if is_whole {
                note.marks
            } else {
                Marks::default()
            },
            bytes,
            asked: if is_whole { note.asked } else { 0 },
        })
    }

    /// Keep `bytes`, or what is there already if nothing has changed. That has to
    /// be `content`, the mark of what the home goes by. If the disk has not taken
    /// that, it has an older one, and the marks are not about it.
    ///
    /// # Errors
    /// The disk does not take it.
    pub fn put(
        &self,
        id: &str,
        address: &Address,
        bytes: Option<&[u8]>,
        content: &str,
        marks: &Marks,
        asked: i64,
    ) -> io::Result<()> {
        let is_open = self.is_open.lock();
        if !*is_open {
            return Ok(());
        }
        cave_home_files::create_folder(&self.folder)?;
        let there = if let Some(bytes) = bytes {
            write(&self.calendar(id), bytes)?;
            mark(bytes)
        } else {
            mark(&fs::read(self.calendar(id))?)
        };
        let is_newest = there == content;
        let note = Note {
            address: address.mark(),
            content: there,
            marks: if is_newest {
                marks.clone()
            } else {
                Marks::default()
            },
            asked: if is_newest { asked } else { 0 },
        };
        write(&self.note(id), &serde_json::to_vec(&note)?)?;
        drop(is_open);
        Ok(())
    }

    /// Forget everything but the calendars `ids`: what somebody has taken out
    /// of the home does not stay on its disk.
    pub fn forget_others(&self, ids: &[&str]) {
        let Ok(files) = fs::read_dir(&self.folder) else {
            return;
        };
        for file in files.flatten() {
            let path = file.path();
            let is_ours = path
                .extension()
                .is_some_and(|end| end == "ics" || end == "json" || end == "new");
            let id = path.file_stem().and_then(|name| name.to_str());
            if is_ours && id.is_some_and(|id| !ids.contains(&id)) {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

/// Write a file so that whoever reads it finds the whole one, or the one from
/// before.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    match fs::remove_file(&new) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = cave_home_files::create(&new)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// That goes for the calendars that the home keeps itself as well, and what
    /// goes wrong leaves the file as it is.
    #[test]
    fn nobody_changes_an_own_calendar_after_the_end() -> Result<(), Box<dyn std::error::Error>> {
        let name = format!("cave-home-calendar-own-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        let shelf = Shelf::below(&folder);
        let change = |text: &'static [u8]| {
            shelf.change_own("ours", |before| Ok::<_, io::Error>((text.to_vec(), before)))
        };
        assert_eq!(change(b"1")?, Some(None));
        assert_eq!(change(b"2")?, Some(Some(b"1".to_vec())));
        let fails = |_| Err::<(Vec<u8>, ()), _>(io::Error::other("no"));
        assert!(shelf.change_own("ours", fails).is_err());
        shelf.close();
        assert_eq!(change(b"3")?, None);
        assert_eq!(fs::read(shelf.own("ours"))?, b"2");
        fs::remove_dir_all(&folder)?;
        Ok(())
    }

    /// Another home may have the folder once this one has let go of it.
    #[test]
    fn nothing_is_put_there_after_the_end() -> Result<(), Box<dyn std::error::Error>> {
        let name = format!("cave-home-calendar-shelf-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        let address = Address::new("https://example.org/bins.ics")?;
        let shelf = Shelf::below(&folder);
        let kept = |shelf: &Shelf| shelf.take("bins", &address).map(|kept| kept.bytes);
        shelf.put(
            "bins",
            &address,
            Some(b"one"),
            &mark(b"one"),
            &Marks::default(),
            0,
        )?;
        shelf.close();
        shelf.put(
            "bins",
            &address,
            Some(b"two"),
            &mark(b"two"),
            &Marks::default(),
            0,
        )?;
        assert_eq!(kept(&shelf).as_deref(), Some(&b"one"[..]));
        fs::remove_dir_all(&folder)?;
        Ok(())
    }
}
