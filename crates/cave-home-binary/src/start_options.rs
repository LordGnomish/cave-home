// SPDX-License-Identifier: Apache-2.0
//! The options that a home starts with as a service, in the copies of the home.
//!
//! They are outside of the data folder, in the file [`options::PATH`]. A copy of
//! the home of the service has that file as [`COPY_NAME`], like a file of the
//! home, so that every program that can restore a copy can restore this one.
//!
//! [`put_back`] takes the options out of it, and nothing else that stands there.
//! The file belongs to root and says how the system starts the home, and the copy
//! comes from the home: what it says is not to count for more than options do.
//! The file on the new card stays as it is otherwise.

use crate::config::ConfigLayer;
use crate::options;
use cave_home_backup::{BackupError, Copying, Part};
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// What the file is called in a copy.
pub const COPY_NAME: &str = "start-options.txt";

/// Copies the file at `path`.
pub struct StartOptions {
    path: PathBuf,
}

impl StartOptions {
    /// That for the home in `data_dir`, if it is the one that the options in
    /// `path` start.
    pub fn of(data_dir: &Path, path: &Path) -> Option<Self> {
        is_started_by(path, data_dir).then(|| Self {
            path: path.to_owned(),
        })
    }
}

/// Whether the service with its options in `path` has its home in `data_dir`.
/// Options with a slip start none, and are those of the usual folder.
fn is_started_by(path: &Path, data_dir: &Path) -> bool {
    let chosen = options::read(path).ok().flatten();
    let chosen = chosen.and_then(|options| options.data_dir);
    let folder = chosen.or_else(|| ConfigLayer::defaults().data_dir);
    folder.is_some_and(|folder| Path::new(&folder) == data_dir)
}

impl Part for StartOptions {
    fn name(&self) -> &'static str {
        "the options your home starts with"
    }

    fn owns(&self) -> Vec<PathBuf> {
        vec![COPY_NAME.into()]
    }

    fn copy(&self, into: &mut Copying<'_>) -> Result<(), BackupError> {
        let content = match fs::read(&self.path) {
            Ok(content) => content,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(BackupError::Part {
                    part: format!("{}, `{}`", self.name(), self.path.display()),
                    reason: error.to_string(),
                });
            }
        };
        let bytes = content.len() as u64;
        into.file(Path::new(COPY_NAME), 0o600, bytes, &mut &content[..])
    }
}

/// Have the home that was restored to `data_dir` start with the options from its
/// copy, which the service finds in the file at `path`. Returns what there is to
/// say about it.
pub fn put_back(data_dir: &Path, path: &Path) -> Option<String> {
    let copy = data_dir.join(COPY_NAME);
    let text = match fs::read(&copy) {
        Ok(text) => String::from_utf8_lossy(&text).into_owned(),
        Err(_) => return None,
    };
    let wanted = options::words_in(&text);
    let said = |why: &str| {
        Some(format!(
            "The options your home was started with are in {}{why}",
            copy.display()
        ))
    };
    if options::in_text(&text).is_err() {
        return said(". There is a slip in them, so they do not count now.");
    }
    let there = match fs::read(path) {
        Ok(there) => String::from_utf8_lossy(&there).into_owned(),
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(_) => return said(", and do not count now."),
    };
    if options::words_in(&there) != wanted {
        // The home would be looked for in another folder, now or then.
        if !is_started_by(path, data_dir) || !is_started_by(&copy, data_dir) {
            return said(", and do not count now.");
        }
        let Some(text) = with_options(&there, &wanted) else {
            return said(", and do not count now.");
        };
        if let Err(error) = replace(path, &text) {
            return said(&format!(
                ", and do not count now, because {} cannot be written ({error}).",
                path.display()
            ));
        }
        let _ = fs::remove_file(&copy);
        return Some(format!(
            "It starts with the options it had, which are in {} again.",
            path.display()
        ));
    }
    let _ = fs::remove_file(&copy);
    None
}

/// The file `there` with the options `wanted` instead of its own.
fn with_options(there: &str, wanted: &[String]) -> Option<String> {
    let mut text = there.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    // The last ones count.
    text.push_str(
        "\n# These came back with the copy of your home, and count instead of those above:\n",
    );
    text.push_str(&options::line_for(wanted));
    (options::words_in(&text) == wanted).then_some(text)
}

/// Have `text` in the file at `path`, which is there in full at every moment.
/// Everybody may read it, as the one of the package.
fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let unfinished = folder.join(format!(".{name}.unfinished"));
    match fs::remove_file(&unfinished) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = cave_home_files::create(&unfinished)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.set_permissions(fs::Permissions::from_mode(0o644)))
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&unfinished, path));
    if let Err(error) = written {
        let _ = fs::remove_file(&unfinished);
        return Err(error);
    }
    fs::File::open(folder)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::{COPY_NAME, StartOptions, put_back};
    use crate::options::{line_for, words_in};
    use cave_home_backup::{About, Backup, Restore};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::Arc;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A folder with a home in `home`, and the file of the service for it.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> std::io::Result<Self> {
            let name = format!("cave-home-start-options-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&folder);
            for part in ["home", "stick"] {
                fs::create_dir_all(folder.join(part))?;
            }
            Ok(Self(folder))
        }

        fn at(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }

        /// Options for the home in this place.
        fn options(&self, home: &str, more: &str) -> String {
            let home = self.at(home);
            format!(
                "CAVE_HOME_OPTIONS=\"--data-dir '{}' {more}\"\n",
                home.display()
            )
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_options_are_in_a_copy_and_come_back() -> TestResult {
        let place = Place::new("whole")?;
        let (home, file, new) = (place.at("home"), place.at("options"), place.at("new"));
        // The rest of the file is about more than the home.
        let before = format!(
            "{}LD_PRELOAD=/tmp/x\n",
            place.options("new", "--log-level debug")
        );
        // It is the home of the service as long as the copy is made.
        fs::write(&file, place.options("home", ""))?;
        let part = StartOptions::of(&home, &file).ok_or("not the home of the service")?;
        fs::write(&file, &before)?;
        assert!(StartOptions::of(&home, &file).is_none());

        let about = About {
            program: "1.0.0".to_owned(),
            home: "Our home".to_owned(),
        };
        let backup = Backup::new(&home, about).with_part(Arc::new(part));
        let key = backup.choose(&place.at("stick"))?.key.ok_or("no key")?;
        let made = backup.make()?;
        let restore = Restore {
            file: &made.folder.join(&made.name),
            key: &key,
            data_dir: &new,
            replace: false,
            program: "1.0.0",
        };
        restore.run()?;
        assert_eq!(fs::read_to_string(new.join(COPY_NAME))?, before);

        // The file of a new card.
        let fresh = format!("# A remark.\n{}", place.options("new", ""));
        fs::write(&file, &fresh)?;
        let said = put_back(&new, &file).ok_or("nothing was said")?;
        assert!(said.contains("the options it had"), "{said}");
        let now = fs::read_to_string(&file)?;
        assert_eq!(words_in(&now), words_in(&before));
        assert!(
            now.starts_with(&fresh) && !now.contains("LD_PRELOAD"),
            "{now}"
        );
        assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o644);
        assert!(!new.join(COPY_NAME).exists());
        Ok(())
    }

    #[test]
    fn a_home_without_that_file_has_a_copy_too() -> TestResult {
        let place = Place::new("without")?;
        let part = StartOptions {
            path: place.at("options"),
        };
        let about = About {
            program: "1.0.0".to_owned(),
            home: "Our home".to_owned(),
        };
        let backup = Backup::new(place.at("home"), about).with_part(Arc::new(part));
        backup.choose(&place.at("stick"))?;
        backup.make()?;
        assert_eq!(put_back(&place.at("home"), &place.at("options")), None);
        // What is there and cannot be read is not left out without a word.
        fs::create_dir(place.at("options"))?;
        let error = backup.make().err().ok_or("there is a copy")?.to_string();
        assert!(
            error.contains("the options your home starts with"),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn options_are_written_as_they_are_read() {
        for words in [
            &[][..],
            &["--log-level", "debug"],
            &["--data-dir", "/srv/our home", "--name", ""],
            &[
                "a\"b",
                "it's",
                "back\\slash",
                "$HOME",
                "`x`",
                "köy",
                "#",
                "two\nlines",
            ],
        ] {
            let words: Vec<String> = words.iter().map(ToString::to_string).collect();
            assert_eq!(words_in(&line_for(&words)), words);
        }
    }

    /// Then the file of the service is as it was, and the person knows where the
    /// options are.
    #[test]
    fn options_that_cannot_count_are_named() -> TestResult {
        let place = Place::new("named")?;
        let (home, file) = (place.at("home"), place.at("options"));
        let copy = home.join(COPY_NAME);
        let another = place.options("another", "");
        for (kept, there) in [
            (
                place.options("home", "--no-such-option"),
                place.options("home", ""),
            ),
            (place.options("home", ""), another.clone()),
            (another, place.options("home", "")),
        ] {
            fs::write(&copy, &kept)?;
            fs::write(&file, &there)?;
            let said = put_back(&home, &file).ok_or("nothing was said")?;
            assert!(said.contains(&*copy.to_string_lossy()), "{said}");
            let is_a_slip = kept.contains("--no-such-option");
            assert_eq!(said.contains("a slip"), is_a_slip, "{said}");
            assert_eq!(fs::read_to_string(&file)?, there);
            assert_eq!(fs::read_to_string(&copy)?, kept);
        }
        // The same ones are there already.
        fs::write(&copy, place.options("home", ""))?;
        fs::write(&file, place.options("home", ""))?;
        assert_eq!(put_back(&home, &file), None);
        assert!(!copy.exists());
        Ok(())
    }
}
