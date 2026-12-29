// SPDX-License-Identifier: Apache-2.0
//! A copy that an earlier program made.
//!
//! The one in `tests/written-2026-12-29` is of an invented home. The program of
//! that day made it, and it is never made again: each later one has to restore
//! it. How it was made stands in the `README.md` of that folder in
//! `cave-home-kine-rs`.

use crate::support::{PROGRAM, Scratch, TestResult, about, file_of, restore_to, tree};
use cave_home_backup::{Backup, RecoveryKey, check};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;

const COPY: &[u8] = include_bytes!("../written-2026-12-29/cave-home-2026-12-29-021700Z.age");

/// The key on the paper of the invented home: 32 zeros. The last letters are
/// their check sum.
fn paper() -> TestResult<RecoveryKey> {
    Ok(format!("AGE-SECRET-KEY-1{}8H00W3", "Q".repeat(52)).parse()?)
}

/// The case to avoid: a copy that was made with the version of today and cannot
/// be restored.
#[test]
fn a_copy_that_an_earlier_program_made_is_restored() -> TestResult {
    let scratch = Scratch::new()?;
    let file = scratch.path().join("copy.age");
    fs::write(&file, COPY)?;
    let home = scratch.home();
    restore_to(&home, &file, &paper()?)?;
    let mut found = tree(&home)?;
    let settings = found.remove(OsStr::new("backup.json"));
    assert!(settings.is_some_and(|(mode, _)| mode == 0o600));
    let expected = BTreeMap::from([
        ("history".into(), (0o750, None)),
        ("history/log-1".into(), (0o600, Some(vec![7; 600]))),
        (
            "names-and-rooms.json".into(),
            (0o600, Some(br#"{"version":1}"#.to_vec())),
        ),
    ]);
    assert_eq!(found, expected);

    // It goes on with its copies, and the paper opens the new ones as well.
    let backup = Backup::new(&home, about());
    assert_eq!(backup.place()?.as_deref(), Some(Path::new("/media/stick")));
    fs::create_dir(scratch.stick())?;
    assert!(backup.choose(&scratch.stick())?.key.is_none());
    let contents = check(&file_of(&backup.make()?), &paper()?, PROGRAM)?;
    assert_eq!(contents.files(), 3);
    Ok(())
}
