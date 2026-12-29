// SPDX-License-Identifier: Apache-2.0
//! The files of the lists. Nothing here deletes one.

use super::item::List;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

/// The folder below that of the home.
const FOLDER: &str = "lists";

#[derive(Debug, Clone)]
pub struct Shelf(PathBuf);

impl Shelf {
    pub fn below(folder: &Path) -> Self {
        Self(folder.join(FOLDER))
    }

    pub fn file(&self, id: &str) -> PathBuf {
        self.0.join(format!("{id}.json"))
    }

    /// The list `id`, an empty one if nobody has written anything into it yet.
    ///
    /// # Errors
    /// Why nobody can read it.
    pub fn read(&self, id: &str) -> Result<List, String> {
        match fs::read(self.file(id)) {
            Ok(bytes) => List::read(&bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(List::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Write the list `id` so that whoever reads it finds the whole one, or the
    /// one from before. It is on the disk then, whatever happens to the power.
    pub fn write(&self, id: &str, list: &List) -> io::Result<()> {
        let bytes = list.to_bytes()?;
        cave_home_files::create_folder(&self.0)?;
        let path = self.file(id);
        // A copy of the home does not have files with such a name.
        let new = self.0.join(format!(".{id}.json.unfinished"));
        match fs::remove_file(&new) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = cave_home_files::create(&new)?;
        let written = file.write_all(&bytes).and_then(|()| file.sync_all());
        let written = written.and_then(|()| fs::rename(&new, path));
        if let Err(error) = written {
            // A full disk needs the room.
            let _ = fs::remove_file(&new);
            return Err(error);
        }
        // The new name is on the disk as well.
        File::open(&self.0)?.sync_all()
    }
}
