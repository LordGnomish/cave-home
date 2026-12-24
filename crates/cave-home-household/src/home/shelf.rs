// SPDX-License-Identifier: Apache-2.0
//! The files of the lists. Nothing here deletes one.

use super::item::List;
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

/// The folder below that of the home.
const FOLDER: &str = "lists";

/// The longest file that is read. A list of a family has a thousandth of that.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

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
        let file = self.file(id);
        let bytes = fs::metadata(&file).and_then(|about| {
            if about.len() > MAX_BYTES {
                return Err(io::Error::other("it is too long"));
            }
            fs::read(&file)
        });
        match bytes {
            Ok(bytes) => List::read(&bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(List::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Write the list `id` so that whoever reads it finds the whole one, or the
    /// one from before.
    pub fn write(&self, id: &str, list: &List) -> io::Result<()> {
        let bytes = list.to_bytes()?;
        cave_home_files::create_folder(&self.0)?;
        let path = self.file(id);
        let new = path.with_extension("new");
        match fs::remove_file(&new) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = cave_home_files::create(&new)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&new, path)
    }
}
