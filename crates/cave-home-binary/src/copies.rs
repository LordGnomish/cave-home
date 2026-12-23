// SPDX-License-Identifier: Apache-2.0
//! The commands for the copies of a home: `cave-home backup` and
//! `cave-home restore`.
//!
//! They work on the files in the data folder, whether the home runs or not.
//! cave-home-backup says what a copy is, and what can go wrong with one.

use crate::version::BuildInfo;
use cave_home_backup::{About, Backup, BackupError, RecoveryKey, Restore, check as check_copy};
use std::fmt::Write as _;
use std::io::{BufRead, ErrorKind, Write};
use std::path::Path;

/// What a command has to say, or the sentence with which it fails.
type Said = Result<String, String>;

fn backup_of(data_dir: &Path, home: &str) -> Backup {
    let about = About {
        program: BuildInfo::current().version.to_owned(),
        home: home.to_owned(),
    };
    Backup::new(data_dir, about)
}

/// `error` for a person at the hub.
fn sentence(error: &BackupError) -> String {
    let reason = error.reason().map(std::io::Error::kind);
    if reason == Some(ErrorKind::PermissionDenied) {
        return format!("{error}; it may be enough to put `sudo` in front of this command");
    }
    error.to_string()
}

/// `cave-home backup [folder]`: make a copy, in `folder` from now on if one is
/// named. A new key is said to `out` before the copy is made: that may take
/// long, or fail.
///
/// # Errors
/// There is no new copy, as a sentence for the person at the hub.
pub fn make(data_dir: &Path, home: &str, folder: Option<&str>, out: &mut dyn Write) -> Said {
    let backup = backup_of(data_dir, home);
    let failed = |error: BackupError| sentence(&error);
    if let Some(folder) = folder {
        let chosen = backup.choose(Path::new(folder)).map_err(failed)?;
        let mut said = format!(
            "The copies of your home go to {} from now on.\n",
            chosen.folder.display()
        );
        if chosen.is_on_the_same_disk {
            said.push_str(
                "\nThis folder is on the same disk as your home. If that breaks, both are gone: \
                 is the stick plugged in, and is this its folder?\n",
            );
        }
        if let Some(key) = &chosen.key {
            said.push_str(&to_write_down(key));
        }
        writeln!(out, "{said}").map_err(|error| error.to_string())?;
    }
    let made = backup.make().map_err(failed)?;
    Ok(format!(
        "There is a new copy of your home, and it is whole: {} ({}).",
        made.folder.join(&made.name).display(),
        size(made.bytes)
    ))
}

fn to_write_down(key: &RecoveryKey) -> String {
    format!(
        "\nWrite this key down on paper, and keep it where you keep your passport:\n\n    \
         {}\n\nNo copy can be opened without it, and it is shown only now. Your hub does not \
         keep it. The blanks do not matter.\n",
        key.to_write_down()
    )
}

/// `cave-home backup new-key`.
///
/// # Errors
/// There is no new key, as a sentence for the person at the hub.
pub fn new_key(data_dir: &Path, home: &str) -> Said {
    let key = backup_of(data_dir, home).new_key();
    let key = key.map_err(|error| sentence(&error))?;
    Ok(format!(
        "Your home has a new key for its copies from now on.\n{}\nKeep the old paper as well: \
         the older copies still need the older key.",
        to_write_down(&key)
    ))
}

/// `cave-home backup status`.
///
/// # Errors
/// It is not known, as a sentence for the person at the hub.
pub fn status(data_dir: &Path, home: &str) -> Said {
    let backup = backup_of(data_dir, home);
    let failed = |error: BackupError| sentence(&error);
    let Some(place) = backup.place().map_err(failed)? else {
        return Ok(BackupError::NoPlaceChosen.to_string());
    };
    let status = backup.status().map_err(failed)?;
    let mut said = format!("The copies of your home go to {}.\n", place.display());
    said.push_str(&status.last_good.map_or_else(
        || "There is no copy yet.".to_owned(),
        |made| {
            format!(
                "The last good copy is of {} ({}): {}",
                made.when(),
                size(made.bytes),
                made.folder.join(&made.name).display()
            )
        },
    ));
    if let Some(problem) = status.problem {
        said.push_str("\nThe last attempt after that did not work: ");
        said.push_str(&problem.what);
    }
    Ok(said)
}

/// `cave-home backup check <file>`: see whether a copy is whole and the key
/// opens it. `typed` is where the person types the key.
///
/// # Errors
/// It is not, as a sentence for the person at the hub.
pub fn check(file: &str, typed: &mut dyn BufRead) -> Said {
    let key = ask_for_key(typed)?;
    let contents = check_copy(Path::new(file), &key, BuildInfo::current().version);
    let contents = contents.map_err(|error| sentence(&error))?;
    Ok(format!(
        "This copy is whole, and your key opens it: `{}` as it was on {}, with {} files ({}). \
         Nothing was changed.",
        contents.home,
        contents.when(),
        contents.files(),
        size(contents.bytes())
    ))
}

/// `cave-home restore <file>`: put the home back from a copy. `typed` is where
/// the person types the key.
///
/// # Errors
/// Everything is as it was, as a sentence for the person at the hub.
pub fn restore(data_dir: &Path, file: &str, replace: bool, typed: &mut dyn BufRead) -> Said {
    let key = ask_for_key(typed)?;
    let restore = Restore {
        file: Path::new(file),
        key: &key,
        data_dir,
        replace,
        program: BuildInfo::current().version,
    };
    let restored = restore.run().map_err(|error| sentence(&error))?;
    let mut said = format!(
        "Your home is back in {}, as it was on {}: {} files ({}).\nStart it with `cave-home run`, \
         or the way you always do.",
        restored.folder.display(),
        restored.contents.when(),
        restored.contents.files(),
        size(restored.contents.bytes())
    );
    if let Some(aside) = restored.kept_aside {
        let aside = aside.display();
        // Writing to a text does not fail.
        let _ = write!(
            said,
            "\nThe home that was there before is in {aside}. Delete it when everything works."
        );
    }
    Ok(said)
}

/// Have the person type the key. It is not a word of the command: those can be
/// seen by everybody on this computer, and are kept by the shell.
fn ask_for_key(typed: &mut dyn BufRead) -> Result<RecoveryKey, String> {
    eprintln!("Type the key from your paper, and press Enter:");
    let mut line = String::new();
    let read = typed.read_line(&mut line);
    if read.map_err(|error| error.to_string())? == 0 || line.trim().is_empty() {
        return Err("no key was typed, and nothing was changed".to_owned());
    }
    line.parse().map_err(|error: BackupError| error.to_string())
}

/// `bytes` in the unit a person expects.
fn size(bytes: u64) -> String {
    let unit = |unit: u64| {
        let tenths = bytes / (unit / 10);
        format!("{}.{}", tenths / 10, tenths % 10)
    };
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{} KB", bytes / 1_000),
        1_000_000..1_000_000_000 => format!("{} MB", unit(1_000_000)),
        _ => format!("{} GB", unit(1_000_000_000)),
    }
}

#[cfg(test)]
mod tests {
    use super::size;

    #[test]
    fn a_size_is_said_in_the_unit_a_person_expects() {
        for (bytes, said) in [
            (0, "0 bytes"),
            (999, "999 bytes"),
            (1_999, "1 KB"),
            (999_999, "999 KB"),
            (1_250_000, "1.2 MB"),
            (2_000_000_000, "2.0 GB"),
        ] {
            assert_eq!(size(bytes), said);
        }
    }
}
