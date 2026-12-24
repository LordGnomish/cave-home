// SPDX-License-Identifier: Apache-2.0
//! A part that knows how its files are copied: a database.

use crate::support::{TestResult, chosen, file_of, restore_to, small_home};
use cave_home_backup::{BackupError, Contents, Copying, Part, check};
use rusqlite::Connection;
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

/// A database that is written all the time. It makes a copy of itself in the
/// room there is for that, and the copy goes into the archive.
struct Database(PathBuf);

impl Part for Database {
    fn name(&self) -> &'static str {
        "the test database"
    }

    fn owns(&self) -> Vec<PathBuf> {
        ["", "-wal", "-shm"]
            .map(|end| PathBuf::from(format!("things.db{end}")))
            .into()
    }

    fn copy(&self, into: &mut Copying<'_>) -> Result<(), BackupError> {
        let failed = |reason: rusqlite::Error| BackupError::Part {
            part: self.name().to_owned(),
            reason: reason.to_string(),
        };
        let whole = into.scratch()?.join("things.db");
        let database = Connection::open(&self.0).map_err(failed)?;
        database
            .busy_timeout(Duration::from_secs(10))
            .map_err(failed)?;
        let to = whole.to_string_lossy();
        database.execute("VACUUM INTO ?1", [&to]).map_err(failed)?;
        let unreadable = |reason| BackupError::Unreadable {
            path: whole.clone(),
            reason,
        };
        let mut file = File::open(&whole).map_err(unreadable)?;
        let len = file.metadata().map_err(unreadable)?.len();
        into.file(Path::new("things.db"), 0o600, len, &mut file)
    }
}

/// Every change moves something from one place to the other. In a copy the sum
/// is always the same.
#[test]
fn a_database_is_copied_by_its_part_while_it_is_written() -> TestResult {
    let scratch = small_home()?;
    let path = scratch.home().join("things.db");
    let mut database = Connection::open(&path)?;
    database.pragma_update(None, "journal_mode", "WAL")?;
    database.execute_batch(
        "CREATE TABLE places (id INTEGER PRIMARY KEY, many INTEGER);
         INSERT INTO places VALUES (1, 100000), (2, 0);",
    )?;
    let is_over = Arc::new(AtomicBool::new(false));
    let writer = thread::spawn({
        let is_over = is_over.clone();
        move || -> rusqlite::Result<()> {
            while !is_over.load(Ordering::Relaxed) {
                let change = database.transaction()?;
                change.execute("UPDATE places SET many = many - 1 WHERE id = 1", [])?;
                change.execute("UPDATE places SET many = many + 1 WHERE id = 2", [])?;
                change.commit()?;
            }
            Ok(())
        }
    });
    let (backup, key) = chosen(&scratch)?;
    let backup = backup.with_part(Arc::new(Database(path)));
    for round in 0..10 {
        let file = file_of(&backup.make()?);
        let contents: Contents = check(&file, &key, "1.4.0")?;
        let names = contents.items.iter().map(|item| item.path.as_path());
        let of_it = names.filter(|name| name.to_string_lossy().contains("things"));
        assert_eq!(of_it.collect::<Vec<_>>(), [Path::new("things.db")]);
        let to = scratch.path().join(format!("new-{round}"));
        restore_to(&to, &file, &key)?;
        let copy = Connection::open(to.join("things.db"))?;
        let sum: i64 = copy.query_row("SELECT sum(many) FROM places", [], |row| row.get(0))?;
        assert_eq!(sum, 100_000);
    }
    is_over.store(true, Ordering::Relaxed);
    writer.join().map_err(|_| "the writer has ended")??;
    assert!(
        !crate::support::names(&scratch.home())?
            .iter()
            .any(|name| name.contains("scratch"))
    );
    Ok(())
}

/// A part copies one file. The folders above it are for whom the home is.
#[test]
fn the_folders_above_a_file_of_a_part_are_like_all_others() -> TestResult {
    struct Deep;
    impl Part for Deep {
        fn name(&self) -> &'static str {
            "the test"
        }
        fn owns(&self) -> Vec<PathBuf> {
            vec!["deep".into()]
        }
        fn copy(&self, into: &mut Copying<'_>) -> Result<(), BackupError> {
            into.file(Path::new("deep/er/file"), 0o600, 2, &mut &b"it"[..])
        }
    }
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let made = backup.with_part(Arc::new(Deep)).make()?;
    let to = scratch.path().join("new");
    std::fs::create_dir(&to)?;
    // Only root can give a folder to somebody else.
    let is_given = std::os::unix::fs::chown(&to, Some(4711), Some(4712)).is_ok();
    restore_to(&to, &file_of(&made), &key)?;
    for name in ["deep", "deep/er", "deep/er/file"] {
        let about = std::fs::metadata(to.join(name))?;
        assert!(!is_given || about.uid() == 4711, "{name}: {}", about.uid());
    }
    Ok(())
}

/// What a part cannot copy is said with its name, and there is no copy without
/// it.
#[test]
fn a_part_that_fails_is_named() -> TestResult {
    struct Broken;
    impl Part for Broken {
        fn name(&self) -> &'static str {
            "the greenhouse"
        }
        fn owns(&self) -> Vec<PathBuf> {
            Vec::new()
        }
        fn copy(&self, _: &mut Copying<'_>) -> Result<(), BackupError> {
            Err(BackupError::Part {
                part: "the greenhouse".to_owned(),
                reason: "no water".to_owned(),
            })
        }
    }
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    let error = backup.with_part(Arc::new(Broken)).make().err();
    let said = error.ok_or("made")?.to_string();
    assert!(
        said.contains("the greenhouse") && said.contains("no water"),
        "{said}"
    );
    assert_eq!(crate::support::copies(&scratch.stick())?.len(), 0);
    Ok(())
}
