// SPDX-License-Identifier: Apache-2.0
//! A database that an earlier program wrote.
//!
//! The files in `tests/written-2026-12-29` are those of an invented home. The
//! program of that day wrote them, and they are never written again: each later
//! one has to read them. `kine.db` was closed after [`first_days`]. In
//! `kine.db-wal` is what lay beside it when the power failed, right after
//! [`last_minute`]. The `README.md` there says how they were made.
#![cfg(feature = "sqlite")]

use cave_home_kine_rs::RangeRequest;
use cave_home_kine_rs::sqlite::SqliteStore;
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const DATABASE: &[u8] = include_bytes!("written-2026-12-29/kine.db");
const BESIDE_IT: &[u8] = include_bytes!("written-2026-12-29/kine.db-wal");

fn first_days(store: &mut SqliteStore) -> TestResult {
    let every_byte: Vec<u8> = (0..=255).collect();
    store.create(b"/lamps/kitchen", b"off", 0)?;
    store.update(b"/lamps/kitchen", b"on", 0)?;
    store.create("/rooms/küche".as_bytes(), &every_byte, 0)?;
    store.create(b"/doors/front", b"locked", 7)?;
    store.delete(b"/lamps/kitchen")?;
    store.create(b"/lamps/kitchen", b"dimmed", 0)?;
    store.compact(2)?;
    store.update(b"/doors/front", b"", 7)?;
    Ok(())
}

fn last_minute(store: &mut SqliteStore) -> TestResult {
    store.update(b"/doors/front", b"open", 7)?;
    Ok(())
}

/// What the home does with the newer program.
fn next_days(store: &mut SqliteStore) -> TestResult {
    store.update(b"/lamps/kitchen", b"off", 0)?;
    store.create(b"/lamps/hall", b"on", 0)?;
    store.revoke_lease_keys(7)?;
    store.compact(store.current_revision()? - 1)?;
    store.defragment()?;
    Ok(())
}

/// A folder of its own for a test, which goes with it.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> TestResult<Self> {
        let path = std::env::temp_dir().join(format!("kine-{name}-{}", std::process::id()));
        // Left over from an earlier process with the same number, if at all.
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Both know the same, of now and of every moment that is not compacted.
fn compare(found: &SqliteStore, expected: &SqliteStore) -> TestResult {
    let all = RangeRequest::all();
    let (floor, newest) = (expected.compacted_revision()?, expected.current_revision()?);
    assert_eq!(found.compacted_revision()?, floor);
    assert_eq!(found.current_revision()?, newest);
    for revision in floor..=newest {
        let then = all.clone().at_revision(revision);
        assert_eq!(found.range(&then)?, expected.range(&then)?, "{revision}");
    }
    assert_eq!(found.range(&all)?, expected.range(&all)?);
    let changes = expected.watch_after(&all, floor)?;
    assert_eq!(found.watch_after(&all, floor)?, changes);
    assert_eq!(found.keys_with_lease(7)?, expected.keys_with_lease(7)?);
    Ok(())
}

/// The database at `path` knows what `expected` does, and goes on from there.
fn is_read(path: &Path, mut expected: SqliteStore) -> TestResult {
    let mut found = SqliteStore::open(path)?;
    compare(&found, &expected)?;
    let lamp = found.range(&RangeRequest::key(b"/lamps/kitchen"))?;
    assert_eq!(lamp.kvs[0].value, b"dimmed");
    let door = found.watch_after(&RangeRequest::key(b"/doors/front"), 4)?;
    assert_eq!(door[0].prev_value, b"locked");
    next_days(&mut found)?;
    next_days(&mut expected)?;
    compare(&found, &expected)?;
    drop(found);
    compare(&SqliteStore::open(path)?, &expected)?;
    let whole = Connection::open(path)?
        .query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))?;
    assert_eq!(whole, "ok");
    Ok(())
}

/// The case to avoid: a file of the database of today that a new version cannot
/// open.
#[test]
fn a_database_that_an_earlier_program_closed_is_read() -> TestResult {
    let folder = Folder::new("closed")?;
    let path = folder.0.join("kine.db");
    fs::write(&path, DATABASE)?;
    let mut expected = SqliteStore::open_in_memory()?;
    first_days(&mut expected)?;
    is_read(&path, expected)
}

/// The last change is only in the file beside the database.
#[test]
fn a_database_of_an_earlier_program_without_power_is_read() -> TestResult {
    let folder = Folder::new("without-power")?;
    let path = folder.0.join("kine.db");
    fs::write(&path, DATABASE)?;
    fs::write(folder.0.join("kine.db-wal"), BESIDE_IT)?;
    let mut expected = SqliteStore::open_in_memory()?;
    first_days(&mut expected)?;
    last_minute(&mut expected)?;
    is_read(&path, expected)
}
