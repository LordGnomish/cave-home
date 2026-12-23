// SPDX-License-Identifier: Apache-2.0
//! Folders that go when a test is over, and a small home in them.

use cave_home_backup::{About, Backup, Made, RecoveryKey, Restore, Restored};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult<T = ()> = Result<T, TestError>;

static NUMBER: AtomicU32 = AtomicU32::new(0);

/// The version of the program in these tests.
pub const PROGRAM: &str = "1.4.0";

/// A folder that is removed when the test is over.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> TestResult<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-backup-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The data folder of the home.
    pub fn home(&self) -> PathBuf {
        self.0.join("home")
    }

    /// The folder for the copies.
    pub fn stick(&self) -> PathBuf {
        self.0.join("stick")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn about() -> About {
    About {
        program: PROGRAM.to_owned(),
        home: "Our home".to_owned(),
    }
}

/// Write a file for its owner only, and the folders above it.
pub fn write(path: &Path, content: impl AsRef<[u8]>) -> TestResult {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, content)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// Write a file the way the parts of the home do: next to its place, and then
/// renamed.
pub fn replace(path: &Path, content: impl AsRef<[u8]>) -> TestResult {
    let name = path.file_name().ok_or("no name")?.to_string_lossy();
    let unfinished = path.with_file_name(format!(".{name}.unfinished"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true).mode(0o600);
    std::io::Write::write_all(&mut options.open(&unfinished)?, content.as_ref())?;
    fs::rename(unfinished, path)?;
    Ok(())
}

/// A home with a few files, and an empty stick.
pub fn small_home() -> TestResult<Scratch> {
    let scratch = Scratch::new()?;
    fs::create_dir(scratch.stick())?;
    let home = scratch.home();
    write(&home.join("names-and-rooms.json"), r#"{"version":1}"#)?;
    write(&home.join("portal-sign-in.txt"), "name: family\n")?;
    write(&home.join("history/log-1"), vec![7; 20_000])?;
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700))?;
    Ok(scratch)
}

/// The copies of the home in `scratch`, for which its stick is chosen, and the
/// key that was made up for them.
pub fn chosen(scratch: &Scratch) -> TestResult<(Backup, RecoveryKey)> {
    let backup = Backup::new(scratch.home(), about());
    let key = backup.choose(&scratch.stick())?.key.ok_or("no key")?;
    Ok((backup, key))
}

pub fn file_of(made: &Made) -> PathBuf {
    made.folder.join(&made.name)
}

/// Restore `file` into the new folder `to`.
pub fn restore_to(to: &Path, file: &Path, key: &RecoveryKey) -> TestResult<Restored> {
    Ok(order(to, file, key, false).run()?)
}

pub const fn order<'a>(
    to: &'a Path,
    file: &'a Path,
    key: &'a RecoveryKey,
    replace: bool,
) -> Restore<'a> {
    Restore {
        file,
        key,
        data_dir: to,
        replace,
        program: PROGRAM,
    }
}

/// What is in a folder, by its path: of every file its permissions and content,
/// of every folder its permissions.
pub type Tree = BTreeMap<OsString, (u32, Option<Vec<u8>>)>;

/// All that is in `folder`.
pub fn tree(folder: &Path) -> TestResult<Tree> {
    let mut found = BTreeMap::new();
    let mut open = vec![folder.to_owned()];
    while let Some(path) = open.pop() {
        for entry in fs::read_dir(&path)? {
            let path = entry?.path();
            let about = fs::metadata(&path)?;
            let mode = about.permissions().mode() & 0o7777;
            let name = path.strip_prefix(folder)?.as_os_str().to_owned();
            if about.is_dir() {
                found.insert(name, (mode, None));
                open.push(path);
            } else {
                found.insert(name, (mode, Some(fs::read(&path)?)));
            }
        }
    }
    Ok(found)
}

/// What of a home is about its copies on this disk, and in no copy.
pub const ONLY_HERE: [&str; 2] = ["backup-status.json", ".backup.lock"];

/// [`tree`] of a home without [`ONLY_HERE`].
pub fn home_tree(folder: &Path) -> TestResult<Tree> {
    let mut found = tree(folder)?;
    for name in ONLY_HERE {
        found.remove(&OsString::from(name));
    }
    Ok(found)
}

/// The names of the files in a folder.
pub fn names(folder: &Path) -> TestResult<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

/// The files with copies of a home in a folder.
pub fn copies(folder: &Path) -> TestResult<Vec<String>> {
    let mut names = names(folder)?;
    names.retain(|name| {
        Path::new(name)
            .extension()
            .is_some_and(|ending| ending == "age")
    });
    Ok(names)
}

/// How often something is done that goes well most of the time: `usually`, or as
/// often as `CAVE_HOME_BACKUP_TEST_ROUNDS` says.
pub fn rounds(usually: u32) -> u32 {
    let said = std::env::var("CAVE_HOME_BACKUP_TEST_ROUNDS").ok();
    said.and_then(|rounds| rounds.parse().ok())
        .unwrap_or(usually)
}

/// Numbers that look like chance and are the same in every run.
pub struct Chance(u64);

impl Chance {
    pub const fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    pub const fn below(&mut self, end: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % end
    }
}
