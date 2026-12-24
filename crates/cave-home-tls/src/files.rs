// SPDX-License-Identifier: Apache-2.0
//! Files with certificates and keys on the disk.

use crate::trouble::Trouble;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::Path;

/// The name of the folder with what the home has made for itself, in its data
/// folder.
pub const FOLDER: &str = "certificates";

/// A certificate with all of those above it has some KB. Something larger is none.
const LARGEST: u64 = 256 * 1024;

/// What is in the file at `path`.
pub fn read(path: &Path) -> Result<Vec<u8>, Trouble> {
    let unreadable = |error| Trouble::Unreadable(path.to_owned(), error);
    // Looked at before it is opened: a named pipe might wait for ever.
    if !fs::metadata(path).map_err(unreadable)?.is_file() {
        return Err(unreadable(io::Error::other("it is no file")));
    }
    let mut content = Vec::new();
    let file = File::open(path).map_err(unreadable)?;
    file.take(LARGEST)
        .read_to_end(&mut content)
        .map_err(unreadable)?;
    Ok(content)
}

/// [`read`], and `None` if there is no such file.
pub fn read_if_there(path: &Path) -> Result<Option<Vec<u8>>, Trouble> {
    match read(path) {
        Ok(content) => Ok(Some(content)),
        Err(Trouble::Unreadable(_, error)) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(trouble) => Err(trouble),
    }
}

/// Have `text` in the file `name` in `folder`, for its owner only. It is written in
/// full under another name before it takes the place of the one from before.
pub fn keep(folder: &Path, name: &str, text: &str) -> Result<(), Trouble> {
    let kept = || {
        cave_home_files::create_folder(folder)?;
        let unfinished = folder.join(format!(".{name}.unfinished"));
        // What an interrupted start has left there.
        match fs::remove_file(&unfinished) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = cave_home_files::create(&unfinished)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&unfinished, folder.join(name))?;
        File::open(folder)?.sync_all()
    };
    kept().map_err(|error: io::Error| Trouble::Folder(folder.to_owned(), error))
}
