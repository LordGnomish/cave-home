// SPDX-License-Identifier: Apache-2.0
//! The commands for the copies of a home: `cave-home backup` and
//! `cave-home restore`.
//!
//! They work on the files in the data folder, whether the home runs or not.
//! cave-home-backup says what a copy is, and what can go wrong with one.

use crate::options;
use crate::start_options::{self, StartOptions};
use crate::version::BuildInfo;
use cave_home_backup::{
    About, Backup, BackupError, Choice, Chosen, Keep, RecoveryKey, Restore, check as check_copy,
    clear_up as clear_up_after, look_at, may_restore,
};
use std::fmt::Write as _;
use std::io::{BufRead, ErrorKind, Write};
use std::path::Path;
use std::sync::Arc;

/// What a command has to say, or the sentence with which it fails.
type Said = Result<String, String>;

fn backup_of(data_dir: &Path, home: &str) -> Backup {
    let about = About {
        program: BuildInfo::current().package.to_owned(),
        home: home.to_owned(),
    };
    let backup = Backup::new(data_dir, about);
    match StartOptions::of(data_dir, Path::new(options::PATH)) {
        Some(options) => backup.with_part(Arc::new(options)),
        None => backup,
    }
}

/// See to what an interrupted restore of the home in `data_dir` has left, if
/// there is something, and say what has become of it.
#[must_use]
pub fn clear_up(data_dir: &Path) -> Option<String> {
    match clear_up_after(data_dir) {
        // Somebody restores it at this moment.
        Ok(None) | Err(BackupError::Busy) => None,
        Ok(Some(cleared)) => Some(cleared.to_string()),
        Err(error) => Some(format!(
            "an attempt to put your home back from a copy was interrupted, and what it has left \
             could not be cleared up: {} — `sudo cave-home backup` tries again",
            sentence(&error)
        )),
    }
}

/// `error` for a person at the hub.
fn sentence(error: &BackupError) -> String {
    let reason = error.reason().map(std::io::Error::kind);
    if reason == Some(ErrorKind::PermissionDenied) {
        return format!("{error}; it may be enough to put `sudo` in front of this command");
    }
    // The name of a file can have signs in it that do something to a screen.
    error.to_string().replace(char::is_control, "\u{fffd}")
}

/// Where a new key is shown.
pub struct Screen<'a> {
    pub out: &'a mut dyn Write,
    /// Whether a person sees it: it is a terminal, or somebody has said so.
    pub is_seen: bool,
}

impl Screen<'_> {
    /// Say `said` and the new key of `choice`, and have it count only then.
    fn show(&mut self, said: &str, choice: Choice<'_>) -> Result<Chosen, String> {
        let is_new = choice.chosen().key.is_some();
        if is_new && !self.is_seen {
            return Err(
                "nobody would see the new key here, and without it no copy can be opened — say \
                 this command in a terminal, or add `--print-key`; nothing was changed"
                    .to_owned(),
            );
        }
        let key = choice.chosen().key.as_ref();
        let key = key.map_or_else(String::new, |key| to_write_down(key, choice.key_day()));
        let shown = writeln!(self.out, "{said}{key}").and_then(|()| self.out.flush());
        shown.map_err(|error| {
            format!("nothing was changed, because nobody can read this ({error})")
        })?;
        choice.save().map_err(|error| {
            let error = sentence(&error);
            if is_new {
                format!("{error}; the key above opens nothing, so throw the paper away")
            } else {
                error
            }
        })
    }
}

/// `cave-home backup [folder]`: make a copy, in `folder` from now on if one is
/// named. A new key is shown before the copy is made: that may take long, or
/// fail.
///
/// # Errors
/// There is no new copy, as a sentence for the person at the hub.
pub fn make(data_dir: &Path, home: &str, folder: Option<&str>, mut screen: Screen<'_>) -> Said {
    let backup = backup_of(data_dir, home);
    let failed = |error: BackupError| sentence(&error);
    if let Some(folder) = folder {
        let choice = backup.choosing(Path::new(folder)).map_err(failed)?;
        let mut said = format!(
            "The copies of your home go to {} from now on.\n",
            choice.chosen().folder.display()
        );
        if choice.chosen().is_on_the_same_disk {
            said.push_str(
                "\nThis folder is on the same disk as your home. If that breaks, both are gone: \
                 is the stick plugged in, and is this its folder?\n",
            );
        }
        screen.show(&said, choice)?;
    }
    if let Some(cleared) = clear_up(data_dir) {
        // Whoever cannot read this has a copy all the same.
        let _ = writeln!(screen.out, "Before that, {cleared}.");
    }
    let made = backup.make().map_err(failed)?;
    let what = made.warning().map_or_else(
        || "There is a new copy of your home, and it is whole".to_owned(),
        |warning| format!("{warning}.\nThere is a new copy of everything else"),
    );
    Ok(format!(
        "{what}: {} ({}).",
        made.folder.join(&made.name).display(),
        size(made.bytes)
    ))
}

fn to_write_down(key: &RecoveryKey, day: Option<String>) -> String {
    let day = day.map_or_else(String::new, |day| format!(", with the day, {day}"));
    format!(
        "\nWrite this key down on paper{day}, and keep it where you keep your passport:\n\n    \
         {}\n\nNo copy can be opened without it, and it is shown only now. Your hub does not \
         keep it. The blanks do not matter.\n",
        key.to_write_down()
    )
}

/// `cave-home backup new-key`.
///
/// # Errors
/// There is no new key, as a sentence for the person at the hub.
pub fn new_key(data_dir: &Path, home: &str, mut screen: Screen<'_>) -> Said {
    let backup = backup_of(data_dir, home);
    let choice = backup.changing_key().map_err(|error| sentence(&error))?;
    screen.show("This is the new key for the copies of your home.\n", choice)?;
    Ok(
        "It is for all copies from now on. Keep the old paper as well: the older copies still \
         need the older key."
            .to_owned(),
    )
}

/// `cave-home backup keep <days> <weeks> <months>`.
///
/// # Errors
/// It is as it was, as a sentence for the person at the hub.
pub fn keep(data_dir: &Path, home: &str, [daily, weekly, monthly]: [u16; 3]) -> Said {
    let keep = Keep {
        daily,
        weekly,
        monthly,
    };
    let gone = backup_of(data_dir, home).keep(keep);
    let gone = gone.map_err(|error| sentence(&error))?;
    let mut said = format!("{} from now on.", kept(keep));
    if !gone.is_empty() {
        let _ = write!(
            said,
            "\nThese were too many and are gone: {}.",
            gone.join(", ")
        );
    }
    Ok(said)
}

/// How many copies are kept, as a sentence without its end.
fn kept(keep: Keep) -> String {
    let some = |many: u16, one: &str| format!("{many} {one}{}", if many == 1 { "" } else { "s" });
    format!(
        "The last copy of each of {}, {} and {} is kept, and all of the last two days",
        some(keep.daily, "day"),
        some(keep.weekly, "week"),
        some(keep.monthly, "month")
    )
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
    let is_there = backup.last_is_there().map_err(failed)?;
    let mut said = format!("The copies of your home go to {}.\n", place.display());
    said.push_str(&status.last_good.map_or_else(
        || "There is no copy yet.".to_owned(),
        |made| {
            let mut said = format!(
                "The last good copy is of {} ({}): {}",
                made.when(),
                size(made.bytes),
                made.folder.join(&made.name).display()
            );
            if !is_there {
                said.push_str(
                    "\nIt is not there now: plug the stick in, or connect the drive again. If it \
                     is there and the copy is gone, make a new one with `cave-home backup`.",
                );
            }
            if let Some(warning) = made.warning() {
                // Writing to a text does not fail.
                let _ = write!(said, "\n{warning}.");
            }
            said
        },
    ));
    if let Some(keep) = backup.kept().map_err(failed)? {
        let _ = write!(said, "\n{}.", kept(keep));
    }
    if let Some(problem) = status.problem {
        said.push_str("\nThe last attempt after that did not work: ");
        said.push_str(&problem.what);
    }
    let day = backup.key_day().map_err(failed)?;
    let day = day.map_or_else(String::new, |day| format!(" It is of {day}."));
    let _ = write!(
        said,
        "\nOnly the key on your paper opens the copies.{day} If you have no such paper, \
         `cave-home backup new-key` shows you a new key for the copies from then on."
    );
    Ok(said)
}

/// `cave-home backup check <file>`: see whether a copy is whole and the key
/// opens it. `typed` is where the person types the key.
///
/// # Errors
/// It is not, as a sentence for the person at the hub.
pub fn check(file: &str, typed: &mut dyn BufRead) -> Said {
    look_at(Path::new(file)).map_err(|error| sentence(&error))?;
    let key = ask_for_key(typed)?;
    let contents = check_copy(Path::new(file), &key, BuildInfo::current().package);
    let contents = contents.map_err(|error| sentence(&error))?;
    let lacks = contents.warning();
    let lacks = lacks.map_or_else(String::new, |warning| format!("\n{warning}."));
    Ok(format!(
        "This copy is whole, and your key opens it: `{}` as it was on {}, with {} files ({}). \
         Nothing was changed.{lacks}",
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
    // Nobody types sixty letters to hear then that the home still runs.
    let may = may_restore(Path::new(file), data_dir, replace);
    may.map_err(|error| sentence(&error))?;
    let key = ask_for_key(typed)?;
    let restore = Restore {
        file: Path::new(file),
        key: &key,
        data_dir,
        replace,
        program: BuildInfo::current().package,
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
    if let Some(options) = start_options::put_back(&restored.folder, Path::new(options::PATH)) {
        let _ = write!(said, "\n{options}");
    }
    if let Some(cleared) = restored.cleared {
        let _ = write!(said, "\nBefore that, {cleared}.");
    }
    if let Some(lacks) = restored.contents.lacks() {
        let _ = write!(said, "\n{lacks}.");
    }
    if let Some(aside) = restored.kept_aside {
        let aside = aside.display();
        // Writing to a text does not fail.
        let _ = write!(
            said,
            "\nThe home that was there before is in {aside}. Delete it when everything works."
        );
    }
    if let Some(warning) = restored.warning {
        let _ = write!(said, "\nYour home is all right, but {warning}.");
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
