// SPDX-License-Identifier: Apache-2.0
//! Files of the home that are damaged: put aside, so that the home starts.
//!
//! One damaged file is no reason for a dark house. The home starts without what
//! was in it, the file stays next to its old place under a name that says what
//! it is (`names-and-rooms.damaged.json`), and the log says what a person can do.
//!
//! A file is not damaged when a newer program has written it, when its permissions
//! keep the home out, when others can read a password in it, or when somebody has
//! chosen one that is too short. The home does not start then, because a person has
//! to decide.
//!
//! # Rules wait for the names
//!
//! A rule names a device by its id, and the ids are with the names. Without them
//! each device is given one anew, and `light.lamp_2` may be another lamp than
//! before. So as long as damaged names are put aside, the home follows no rules
//! ([`waits_for`]).

use cave_home_hub::{DataFolder, FILE_NAME, Home, HomeConfig, HomeError, PreparedHome};
use cave_home_sign_in::{Purpose, SignIn, SignInError};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// What comes between the name of a damaged file and its ending.
const DAMAGED: &str = ".damaged";

/// What the system says about a disk that cannot be read in this place (EIO,
/// errno(3)).
const BAD_DISK: i32 = 5;

/// Whether nobody will ever read the file because of `reason`.
fn is_the_disk(reason: &io::Error) -> bool {
    reason.raw_os_error() == Some(BAD_DISK)
}

/// The beginning and the ending of the names that `path` has when it is put aside.
fn names_aside(path: &Path) -> (String, String) {
    let part = |part: Option<&OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let ending = path.extension().map_or_else(String::new, |ending| {
        format!(".{}", ending.to_string_lossy())
    });
    (format!("{}{DAMAGED}", part(path.file_stem())), ending)
}

/// Give the damaged file at `path` a name that nothing has. Only this program
/// writes in the folder. Returns where it is now.
fn put_aside(path: &Path) -> io::Result<PathBuf> {
    let (begin, ending) = names_aside(path);
    for number in 1.. {
        let which = if number == 1 {
            String::new()
        } else {
            format!("-{number}")
        };
        let aside = path.with_file_name(format!("{begin}{which}{ending}"));
        match fs::symlink_metadata(&aside) {
            Ok(_) => continue,
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            Err(_) => {}
        }
        fs::rename(path, &aside)?;
        // The new name is on the disk as well.
        if let Some(folder) = path.parent() {
            File::open(folder)?.sync_all()?;
        }
        return Ok(aside);
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// Put the sign-in for `P` in `folder` aside if it is damaged. Whoever asks for it
/// next makes a new one. What cannot be put aside stays, and stops the start with a
/// sentence of its own.
pub fn damaged_sign_in<P: Purpose>(folder: &Path, say: &mut impl FnMut(String)) {
    let (path, what) = match SignIn::<P>::look(folder) {
        Err(SignInError::Damaged { path, .. }) => (path, "is damaged".to_owned()),
        Err(SignInError::Unreadable { path, reason, .. }) if is_the_disk(&reason) => {
            (path, format!("cannot be read any more ({reason})"))
        }
        _ => return,
    };
    let Ok(aside) = put_aside(&path) else { return };
    say(format!(
        "the sign-in for {} in `{}` {what} — that file is `{}` now, and your home has made a new \
         one, which {}; if you want the old one back, correct it, stop your home, and move it to \
         its old place",
        P::WHOSE,
        path.display(),
        aside.display(),
        P::WHO_NEEDS_IT
    ));
}

/// Prepare the home of `config` in `folder`, without its names and rooms if they
/// are damaged.
///
/// # Errors
/// Those of [`Home::prepare_in`] that are no damage.
pub fn prepare_home(
    folder: &DataFolder,
    config: HomeConfig,
    say: &mut impl FnMut(String),
) -> Result<PreparedHome, HomeError> {
    let error = match Home::prepare_in(folder, config.clone()) {
        Err(error) => error,
        prepared => return prepared,
    };
    let (path, what) = match &error {
        HomeError::Damaged { path, .. } => (path, "are damaged".to_owned()),
        HomeError::Unreadable { path, reason } if is_the_disk(reason) => {
            (path, format!("cannot be read any more ({reason})"))
        }
        _ => return Err(error),
    };
    let Ok(aside) = put_aside(path) else {
        return Err(error);
    };
    say(format!(
        "the names and rooms of your home in `{}` {what} — your home starts without them, and \
         that file is `{}` now",
        path.display(),
        aside.display()
    ));
    Home::prepare_in(folder, config)
}

/// The damaged names and rooms in `folder` that no person has seen to yet. The home
/// follows no rules until then.
pub fn waits_for(folder: &Path) -> Option<PathBuf> {
    let (begin, ending) = names_aside(Path::new(FILE_NAME));
    let mut found: Vec<PathBuf> = fs::read_dir(folder)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with(&begin) && name.ends_with(&ending)
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found.into_iter().next()
}

/// Why the home follows no rules, and what a person does about `aside`.
pub fn why_rules_wait(aside: &Path) -> String {
    format!(
        "your home does nothing by itself for now: its names and rooms were damaged, and without \
         them a rule could switch another device than before — stop your home, and correct `{0}` \
         and move it back to `{FILE_NAME}`, or put your home back from a copy; or give your \
         devices their names again, compare your rules with `cave-home devices`, and delete \
         `{0}`. Then start your home again",
        aside.display()
    )
}

#[cfg(test)]
mod tests {
    use super::{damaged_sign_in, prepare_home, waits_for};
    use crate::sign_in::{Devices, FILE_NAME as SIGN_IN};
    use cave_home_hub::{DataFolder, FILE_NAME, HomeConfig, HomeError};
    use std::fs;
    use std::path::PathBuf;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn scratch(name: &str) -> std::io::Result<PathBuf> {
        let folder = std::env::temp_dir().join(format!("cave-home-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder)?;
        Ok(folder)
    }

    /// The system says the same about this file as about a card with a bad place:
    /// nobody can read at its beginning (proc(5)).
    #[test]
    fn what_the_disk_cannot_read_any_more_is_damaged() -> TestResult {
        let folder = scratch("bad-disk")?;
        let mut said = Vec::new();
        for name in [SIGN_IN, FILE_NAME] {
            std::os::unix::fs::symlink("/proc/self/mem", folder.join(name))?;
        }
        damaged_sign_in::<Devices>(&folder, &mut |line| said.push(line));
        assert!(!folder.join(SIGN_IN).is_symlink());
        assert!(folder.join("device-sign-in.damaged.txt").is_symlink());
        let taken = DataFolder::take(&folder)?;
        let _prepared = prepare_home(
            &taken,
            HomeConfig {
                data_dir: folder.clone(),
            },
            &mut |line| said.push(line),
        )?;
        assert_eq!(
            waits_for(&folder),
            Some(folder.join("names-and-rooms.damaged.json"))
        );
        assert_eq!(said.len(), 2, "{said:?}");
        for line in said {
            assert!(line.contains("cannot be read any more"), "{line}");
        }
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// A person has to decide about these, and they are where they were.
    #[test]
    fn what_a_newer_program_has_written_is_not_damaged() -> TestResult {
        let folder = scratch("newer-names")?;
        fs::write(folder.join(FILE_NAME), "{\"version\":99}")?;
        let taken = DataFolder::take(&folder)?;
        let mut said = Vec::new();
        let prepared = prepare_home(
            &taken,
            HomeConfig {
                data_dir: folder.clone(),
            },
            &mut |line| said.push(line),
        );
        assert!(matches!(prepared, Err(HomeError::Newer { .. })));
        assert_eq!(said, [""; 0]);
        assert_eq!(waits_for(&folder), None);
        assert!(folder.join(FILE_NAME).exists());
        fs::remove_dir_all(folder)?;
        Ok(())
    }
}
