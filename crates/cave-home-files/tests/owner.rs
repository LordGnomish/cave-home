// SPDX-License-Identifier: Apache-2.0
//! Who the files of a home belong to.
//!
//! Only root can give a file away, and only root needs it. So these tests see
//! more when root runs them; whoever else does sees that nothing is in the way
//! of a home that runs as an ordinary user.

use cave_home_files::{create, create_folder};
use std::fs::{self, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Somebody who is neither root nor whoever runs the tests.
const SERVICE: u32 = 64_997;

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// A folder for one test, removed when that is over.
struct Folder(PathBuf);

impl Folder {
    fn new() -> io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-files-{}-{number}", std::process::id());
        let folder = Self(std::env::temp_dir().join(name));
        let _ = fs::remove_dir_all(&folder.0);
        fs::create_dir(&folder.0)?;
        Ok(folder)
    }

    /// One that belongs to the service, if that is possible.
    fn of_the_service() -> io::Result<Self> {
        let folder = Self::new()?;
        if am_i_root()? {
            chown(&folder.0, Some(SERVICE), Some(SERVICE))?;
        }
        Ok(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn am_i_root() -> io::Result<bool> {
    Ok(fs::metadata("/proc/self")?.uid() == 0)
}

fn owner(path: &Path) -> io::Result<(u32, u32)> {
    let found = fs::metadata(path)?;
    Ok((found.uid(), found.gid()))
}

#[test]
fn a_new_file_belongs_to_whoever_its_folder_belongs_to() -> TestResult {
    let folder = Folder::of_the_service()?;
    let path = folder.0.join("names.json");
    create(&path)?.write_all(b"{}")?;
    assert_eq!(owner(&path)?, owner(&folder.0)?);
    assert_eq!(fs::read(&path)?, b"{}");
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
    Ok(())
}

/// The folder for temporary files belongs to root, and everybody may use it.
#[test]
fn whoever_cannot_give_a_file_away_keeps_it() -> TestResult {
    let folder = Folder::new()?;
    let path = std::env::temp_dir().join(format!("cave-home-files-{}", std::process::id()));
    let created = create(&path).map(drop);
    let found = owner(&path);
    fs::remove_file(&path)?;
    created?;
    assert_eq!(found?.0, owner(&folder.0)?.0);
    Ok(())
}

#[test]
fn a_file_that_is_there_is_not_touched() -> TestResult {
    let folder = Folder::new()?;
    let path = folder.0.join("names.json");
    fs::write(&path, "before")?;
    let refused = create(&path).err().ok_or("it was created")?;
    assert_eq!(refused.kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&path)?, b"before");
    Ok(())
}

/// All that are missing on the way are made, and one that is there stays as it
/// is.
#[test]
fn a_new_folder_belongs_to_whoever_the_one_above_belongs_to() -> TestResult {
    let folder = Folder::of_the_service()?;
    let (above, below) = (folder.0.join("history"), folder.0.join("history/days"));
    create_folder(&below)?;
    for path in [&above, &below] {
        assert_eq!(owner(path)?, owner(&folder.0)?);
        assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o700);
    }
    fs::set_permissions(&above, Permissions::from_mode(0o750))?;
    create_folder(&below)?;
    create_folder(&above)?;
    assert_eq!(fs::metadata(&above)?.permissions().mode() & 0o777, 0o750);
    let file = folder.0.join("file");
    fs::write(&file, "")?;
    assert!(create_folder(&file).is_err());
    assert!(create_folder(&file.join("below")).is_err());
    Ok(())
}

/// There are places where no folder can be made, and where the system says that
/// something above is missing although everything is there (proc(5)).
#[test]
fn a_place_where_no_folder_can_be_is_an_error() {
    for path in ["/proc/cave-home-data", "/proc/cave-home-data/home"] {
        let created = create_folder(Path::new(path)).map_err(|error| error.kind());
        assert_eq!(created, Err(ErrorKind::NotFound), "{path}");
    }
}
