// SPDX-License-Identifier: Apache-2.0
//! What a home keeps for the day when somebody makes a mistake: a copy of a file
//! from when it was all right.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// Have `text` in the file `name` in `folder`. Nothing is written when it is
/// there already, and only its owner can read it.
///
/// It is written in full under another name and brought to the disk before it
/// takes the place of the one from before, so that there is a whole one at
/// every moment.
pub fn keep(folder: &Path, name: &str, text: &str) -> io::Result<()> {
    let copy = folder.join(name);
    let may_be_kept = fs::metadata(&copy).is_ok_and(|found| {
        let is_open_to_others = found.permissions().mode() & 0o077 != 0;
        found.is_file() && found.len() == text.len() as u64 && !is_open_to_others
    });
    if may_be_kept && fs::read(&copy).is_ok_and(|kept| kept == text.as_bytes()) {
        return Ok(());
    }
    let unfinished = folder.join(format!(".{name}.unfinished"));
    // What an interrupted start has left there.
    match fs::remove_file(&unfinished) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = cave_home_files::create(&unfinished)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&unfinished, &copy));
    if let Err(error) = written {
        let _ = fs::remove_file(&unfinished);
        return Err(error);
    }
    // The new name is on the disk as well.
    File::open(folder)?.sync_all()
}
