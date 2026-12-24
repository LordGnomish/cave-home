// SPDX-License-Identifier: Apache-2.0
//! The last good forecast, on the disk of the home, and when the service can be
//! asked again. A home that starts without internet has its weather all the same,
//! and one that starts again and again does not ask each time.
//!
//! Only the home can read the file: it says roughly where the home is.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The file in the folder of the home.
pub const FILE: &str = "weather-kept.json";

/// Where the forecast of a home is kept. A clone is the same place.
#[derive(Debug, Clone)]
pub struct Shelf {
    file: PathBuf,
    /// Whether something is put there still. Held while it is.
    is_open: Arc<Mutex<bool>>,
}

/// What is kept.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    /// Where it is from, with the place.
    pub address: String,
    /// The answer as it came. `None` if there was none yet.
    pub forecast: Option<String>,
    /// When it was made, as the service writes that.
    pub modified: Option<String>,
    /// When the service was asked last, and from when on it can be asked again,
    /// as seconds of the clock of the home.
    pub asked: i64,
    pub next: i64,
    /// When it has answered last, with a forecast or that nothing has changed.
    #[serde(default)]
    pub answered: Option<i64>,
    /// Whom the service could reach when it said no, if that was its last word.
    #[serde(default)]
    pub refused: Option<String>,
}

impl Shelf {
    pub fn below(folder: &Path) -> Self {
        Self {
            file: folder.join(FILE),
            is_open: Arc::new(Mutex::new(true)),
        }
    }

    /// Wait until what is being put there is there. Nothing is afterwards:
    /// another home may have the folder.
    pub fn close(&self) {
        *self.is_open.lock() = false;
    }

    /// What was kept of the forecast at `address`.
    pub fn take(&self, address: &str) -> Option<Kept> {
        let bytes = fs::read(&self.file).ok()?;
        let kept: Kept = serde_json::from_slice(&bytes).ok()?;
        (kept.address == address).then_some(kept)
    }

    /// Forget the forecast, and where it is from.
    ///
    /// # Errors
    /// It is still there.
    pub fn forget(&self) -> io::Result<()> {
        delete(&self.file)
    }

    /// # Errors
    /// The disk does not take it.
    pub fn put(&self, kept: &Kept) -> io::Result<()> {
        let is_open = self.is_open.lock();
        if *is_open {
            write(&self.file, &serde_json::to_vec(kept)?)?;
        }
        drop(is_open);
        Ok(())
    }
}

/// Delete a file that [`write`] has made, if it is there.
///
/// # Errors
/// It is still there.
pub fn delete(file: &Path) -> io::Result<()> {
    for file in [file, &file.with_extension("new")] {
        match fs::remove_file(file) {
            // Nearly always there is none.
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Write a file so that whoever reads it finds the whole one, or the one from
/// before.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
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

    /// Another home may have the folder once this one has let go of it.
    #[test]
    fn nothing_is_put_there_after_the_end() -> Result<(), Box<dyn std::error::Error>> {
        let name = format!("cave-home-weather-shelf-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        let shelf = Shelf::below(&folder);
        let kept = |asked| Kept {
            address: "here".to_owned(),
            forecast: None,
            modified: None,
            asked,
            next: 0,
            answered: None,
            refused: None,
        };
        let asked = |address| shelf.take(address).map(|kept| kept.asked);
        shelf.put(&kept(1))?;
        assert_eq!((asked("here"), asked("there")), (Some(1), None));
        shelf.close();
        shelf.put(&kept(2))?;
        assert_eq!(asked("here"), Some(1));
        fs::remove_dir_all(&folder)?;
        Ok(())
    }
}
