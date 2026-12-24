// SPDX-License-Identifier: Apache-2.0
//! The files a home keeps in its data folder: whose they are.
//!
//! The home of a household runs as a user of its own, and its folder belongs
//! to that user. Now and then somebody starts it by hand, with `sudo` in front:
//! to watch it, or to try an option. Whatever it saves then would belong to
//! root and be closed to everybody else, and the next start by the system would
//! end with a file that cannot be read.
//!
//! So a file is created with [`create`] and a folder with [`create_folder`]:
//! both belong to whoever the folder around them belongs to. Only root can give
//! a file to somebody else (chown(2)), and nobody else needs it.

use std::fs::{self, DirBuilder, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, fchown, lchown};
use std::path::Path;

/// The user who may give files away.
const ROOT: u32 = 0;

/// Create the file at `path`, for its owner only from the moment it exists, and
/// open it for writing. It belongs to whoever its folder belongs to.
///
/// # Errors
/// It is there already ([`ErrorKind::AlreadyExists`]), or cannot be created.
pub fn create(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    if let Some((user, group)) = heir(&file.metadata()?, path) {
        // Where even root cannot do this, the file is as good as it would be
        // without it: whoever has created it can use it.
        let _ = fchown(&file, Some(user), Some(group));
    }
    Ok(file)
}

/// Create the folder at `path`, for its owner only, and those above it that are
/// missing. Each belongs to whoever the one around it belongs to. A folder that
/// is there stays as it is.
///
/// # Errors
/// One of them cannot be created, or something else has its name.
pub fn create_folder(path: &Path) -> io::Result<()> {
    let create = || DirBuilder::new().mode(0o700).create(path);
    let mut created = create();
    if let Err(error) = &created {
        let above = path.parent();
        if let Some(above) = above.filter(|_| error.kind() == ErrorKind::NotFound) {
            create_folder(above)?;
            // Once more, and that is the answer: there are places where the
            // system says this although the folder above is there (proc(5)).
            created = create();
        }
    }
    match created {
        Ok(()) => {}
        Err(_) if path.is_dir() => return Ok(()),
        Err(error) => return Err(error),
    }
    if let Some((user, group)) = heir(&fs::symlink_metadata(path)?, path) {
        // The folder itself, and nothing that a link with its name leads to.
        let _ = lchown(path, Some(user), Some(group));
    }
    Ok(())
}

/// Who is to have what `created` is about, which root has just created at
/// `path`: the owner of the folder around it and their group. `None` if it has
/// the right owner already.
fn heir(created: &Metadata, path: &Path) -> Option<(u32, u32)> {
    if created.uid() != ROOT {
        return None;
    }
    let folder = path.parent().filter(|path| !path.as_os_str().is_empty());
    let folder = fs::metadata(folder.unwrap_or_else(|| Path::new("."))).ok()?;
    (folder.uid() != ROOT).then(|| (folder.uid(), folder.gid()))
}
