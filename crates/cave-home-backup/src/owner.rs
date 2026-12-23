// SPDX-License-Identifier: Apache-2.0
//! Files for the user the home runs as, also when a person with `sudo` makes
//! them.

use std::fs::Metadata;
use std::io;
use std::os::unix::fs::{MetadataExt, lchown};
use std::path::Path;

/// Give the file or folder at `path` the owner of `folder`. Only root can give
/// something away; for everybody else what they make is theirs, and stays so.
pub fn like(folder: Option<&Metadata>, path: &Path) -> io::Result<()> {
    match folder {
        Some(folder) if rustix::process::geteuid().is_root() => {
            lchown(path, Some(folder.uid()), Some(folder.gid()))
        }
        _ => Ok(()),
    }
}
