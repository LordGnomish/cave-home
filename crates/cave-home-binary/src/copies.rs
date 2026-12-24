// SPDX-License-Identifier: Apache-2.0
//! The commands for the copies of a home: `cave-home backup` and
//! `cave-home restore`.
//!
//! They work on the files in the data folder, whether the home runs or not.
//! cave-home-backup says what a copy is, and what can go wrong with one.
//!
//! The home that runs makes one every night by itself ([`backup_of`]), as the user it
//! runs as, and only where the system lets it write. These commands are root's, so
//! that they ask the home whether it can do there what they have just done
//! ([`answer`]).

use crate::configuration::HomeSettings;
use crate::log::one_line;
use crate::orders;
use crate::version::BuildInfo;
use cave_home_backup::{
    About, Backup, BackupError, Choice, Chosen, Keep, Kind, RecoveryKey, Restore, STICK,
    check as check_copy, lines_for_a_stick, look_at, may_restore,
};
use std::fmt::Write as _;
use std::io::{BufRead, ErrorKind, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::timeout;

/// What a command has to say, or the sentence with which it fails.
type Said = Result<String, String>;

/// What a home is called in its copies if nobody has given it a name.
const WITHOUT_A_NAME: &str = "cave-home";

/// The longest name that a line has room for.
const LONGEST_NAME: usize = 60;

/// Where it is said how a home gets a place that it can write to.
pub const HOW_IT_MAY: &str = "https://github.com/LordGnomish/cave-home/blob/main/docs/backup.md\
                          #when-your-home-may-not-write-there";

/// The name for which the home that runs takes orders about its copies.
pub(crate) const ORDERS: &str = "backup";

/// The one that it knows: try to write where the copies go. The answer is why it
/// cannot, and empty if it can.
const TRY: &str = "try";

/// How long it tries. A drive may stop answering without an error.
const PATIENCE: Duration = Duration::from_secs(10);

/// What makes the copies of the home in `data_dir`, which is called `home`: for the
/// commands, and for the home itself every night. Nothing else does, so that one of
/// them has everything that the other has.
pub(crate) fn backup_of(data_dir: &Path, home: &str) -> Backup {
    let about = About {
        program: BuildInfo::current().version.to_owned(),
        home: home.to_owned(),
    };
    Backup::new(data_dir, about)
}

/// What the home with these `settings` is called in its copies.
#[must_use]
pub fn name_of(settings: &HomeSettings) -> String {
    let name = settings.name.as_deref().map(str::trim);
    let name = name.filter(|name| !name.is_empty());
    one_line(name.unwrap_or(WITHOUT_A_NAME), LONGEST_NAME)
}

/// What the home that runs says to an order about its copies, those of `backup`.
///
/// # Errors
/// It cannot say, and why, for whoever has asked.
pub(crate) async fn answer(backup: Backup, words: Vec<String>) -> Said {
    if words != [TRY] {
        return Err("Your home does not know this order.".to_owned());
    }
    let (sender, tried) = oneshot::channel();
    // The end of the program does not wait for this thread, as it would for one of
    // the runtime: it may never come back.
    let thread = thread::Builder::new().name("backup".to_owned());
    let started = thread.spawn(move || sender.send(backup.can_write()));
    let tried = match started {
        Ok(_) => timeout(PATIENCE, tried).await.ok().and_then(Result::ok),
        Err(_) => None,
    };
    match tried {
        Some(Ok(())) => Ok(String::new()),
        // It writes there at this moment.
        Some(Err(BackupError::Busy)) | None => {
            Err("Your home cannot say that at the moment.".to_owned())
        }
        Some(Err(error)) => Ok(error.to_string()),
    }
}

/// Why the home that runs with its data in `data_dir` cannot write where the copies
/// go. `None` if it can, and if nobody can say.
fn why_not_at_night(data_dir: &Path) -> Option<String> {
    let answer = orders::give(data_dir, ORDERS, &[TRY.to_owned()], |_| {});
    answer.ok().filter(|why| !why.is_empty())
}

/// What a person does then. `lines` are those to type, if it is a stick that some
/// lines open for the home.
fn what_to_do(lines: Option<Vec<String>>) -> String {
    lines.map_or_else(
        || format!("What to do about that is in {HOW_IT_MAY}"),
        |lines| {
            format!(
                "This stick is open for one person only. These lines have the system open it for \
                 your home, from the next start of your hub on:\n\n    {}\n\nAfter that start, \
                 say `sudo cave-home backup {STICK}`. More about it is in {HOW_IT_MAY}",
                lines.join("\n    ")
            )
        },
    )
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
    let made = backup.make().map_err(failed)?;
    let what = made.warning().map_or_else(
        || "There is a new copy of your home, and it is whole".to_owned(),
        |warning| format!("{warning}.\nThere is a new copy of everything else"),
    );
    let mut said = format!(
        "{what}: {} ({}).",
        made.folder.join(&made.name).display(),
        size(made.bytes)
    );
    if let Some(why) = why_not_at_night(data_dir) {
        // Writing to a text does not fail.
        let _ = write!(
            said,
            "\n\nBut your home itself can make none there at night: {why}. {}",
            what_to_do(lines_for_a_stick(data_dir, &made.folder))
        );
    } else if folder.is_some() {
        said.push_str("\nFrom now on your home makes one there every night by itself.");
    }
    Ok(said)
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
        if problem.kind == Kind::NotAllowed {
            said.push_str(
                ".\n`sudo cave-home backup` makes one now, and says what to do about it.",
            );
        }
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
    let contents = check_copy(Path::new(file), &key, BuildInfo::current().version);
    let contents = contents.map_err(|error| sentence(&error))?;
    let lacks = contents.warning();
    let lacks = lacks.map_or_else(String::new, |warning| format!("\n{warning}."));
    Ok(format!(
        "This copy is whole, and your key opens it: `{}` as it was on {}, with {} files ({}). \
         Nothing was changed.{lacks}",
        one_line(&contents.home, LONGEST_NAME),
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
    use super::{
        HOW_IT_MAY, HomeSettings, ORDERS, Screen, WITHOUT_A_NAME, answer, backup_of, make, name_of,
        size, what_to_do,
    };
    use crate::orders::{Counter, Orders};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::task::spawn_blocking;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A folder with a home and a stick, removed when the test is over.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> std::io::Result<Self> {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-copies-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&folder);
            for name in ["home", "stick"] {
                std::fs::create_dir_all(folder.join(name))?;
            }
            Ok(Self(folder))
        }

        /// What the command says that makes a copy there.
        async fn copy(&self) -> Result<String, Box<dyn std::error::Error>> {
            let (home, stick) = (self.0.join("home"), self.0.join("stick"));
            // The home that runs has to answer it meanwhile.
            let said = spawn_blocking(move || {
                let mut out = Vec::new();
                let screen = Screen {
                    out: &mut out,
                    is_seen: true,
                };
                make(&home, WITHOUT_A_NAME, stick.to_str(), screen)
            });
            Ok(said.await??)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The copy of the command is there, and root who has made it has to know that
    /// there will be none at night.
    #[tokio::test]
    async fn a_home_that_cannot_write_there_itself_is_told_about() -> TestResult {
        let folder = Folder::new()?;
        let by_itself = "makes one there every night by itself";
        // It does not run, and nobody can ask it.
        let said = folder.copy().await?;
        assert!(said.contains(by_itself), "{said}");
        let orders = Orders::default();
        let counter = Counter::open(&folder.0.join("home"), orders.clone())?;
        for (says, expected) in [
            (Ok(""), by_itself),
            (Ok("nobody may"), "there at night: nobody may. What to do"),
            // It is not said then.
            (Err("it makes a copy"), by_itself),
        ] {
            let _taking = orders.take_for(ORDERS, move |words, _| async move {
                assert_eq!(words, ["try"]);
                says.map(str::to_owned).map_err(str::to_owned)
            });
            let said = folder.copy().await?;
            assert!(said.contains("There is a new copy of your home"), "{said}");
            assert!(said.contains(expected), "{said}");
            assert_eq!(said.contains(HOW_IT_MAY), says == Ok("nobody may"));
        }
        counter.close().await;
        Ok(())
    }

    /// Whoever can do something about it with some lines finds them there.
    #[test]
    fn a_stick_that_the_desktop_has_opened_comes_with_its_lines() {
        let said = what_to_do(Some(vec!["sudo one".to_owned(), "sudo two".to_owned()]));
        assert!(
            said.contains(":\n\n    sudo one\n    sudo two\n\n"),
            "{said}"
        );
        assert!(
            said.contains("`sudo cave-home backup /media/stick`"),
            "{said}"
        );
        assert!(said.ends_with(HOW_IT_MAY) && what_to_do(None).ends_with(HOW_IT_MAY));
    }

    /// The home says why it cannot write there, and nothing if it can.
    #[tokio::test]
    async fn the_home_tries_to_write_there_when_it_is_asked() -> TestResult {
        let folder = Folder::new()?;
        let backup = backup_of(&folder.0.join("home"), WITHOUT_A_NAME);
        let ask = |word: &str| answer(backup.clone(), vec![word.to_owned()]);
        assert!(ask("try").await?.contains("nobody has said yet"));
        folder.copy().await?;
        assert_eq!(ask("try").await?, "");
        assert!(ask("dance").await.is_err());
        std::fs::rename(folder.0.join("stick"), folder.0.join("away"))?;
        assert!(ask("try").await?.contains("is not there"));
        Ok(())
    }

    /// What the family calls its home stands in each copy, and is shown by `check`.
    #[test]
    fn a_copy_has_the_name_of_the_home() {
        for (name, expected) in [
            (None, WITHOUT_A_NAME),
            (Some(" "), WITHOUT_A_NAME),
            (Some(" Villa\n"), "Villa"),
            (Some("Villa \u{1b}[1m"), "Villa  [1m"),
        ] {
            let settings = HomeSettings {
                name: name.map(str::to_owned),
                ..HomeSettings::default()
            };
            assert_eq!(name_of(&settings), expected);
        }
    }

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
