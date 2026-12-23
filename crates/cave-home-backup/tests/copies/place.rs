// SPDX-License-Identifier: Apache-2.0
//! Where the copies are.

use crate::support::{TestResult, about, chosen, copies, file_of, names, small_home, write};
use cave_home_backup::{Backup, BackupError, Copying, Keep, Part, check};
use cave_home_hub::TestClock;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use time::macros::datetime;

#[test]
fn a_copy_is_for_its_owner_and_nothing_else_is_left() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    let made = backup.make()?;
    assert_eq!(copies(&scratch.stick())?, [made.name.as_str()]);
    assert_eq!(names(&scratch.stick())?.len(), 2, "the copy and the remark");
    let about = fs::metadata(file_of(&made))?;
    assert_eq!(about.permissions().mode() & 0o777, 0o600);
    assert_eq!(about.len(), made.bytes);
    assert_eq!(backup.status()?.last_good, Some(made));
    assert_eq!(backup.status()?.problem, None);
    Ok(())
}

#[test]
fn without_a_place_there_is_no_copy() -> TestResult {
    let scratch = small_home()?;
    let backup = Backup::new(scratch.home(), about());
    let error = backup.make().err();
    assert!(
        matches!(error, Some(BackupError::NoPlaceChosen)),
        "{error:?}"
    );
    Ok(())
}

/// The folder a stick appears in is there without the stick as well. A copy in
/// there would be on the card that breaks.
#[test]
fn a_stick_that_is_not_there_is_noticed() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    let hands = TestClock::at(datetime!(2027-06-01 12:00 UTC));
    let backup = backup.by_clock(hands.clock());
    let good = backup.make()?;
    let away = scratch.path().join("away");
    fs::rename(scratch.stick(), &away)?;
    let mut since = None;
    for is_there in [false, true] {
        hands.pass(Duration::from_secs(3_600));
        if is_there {
            fs::create_dir(scratch.stick())?;
        }
        let error = backup.make().err().ok_or("made")?;
        assert!(matches!(error, BackupError::NotThere { .. }), "{error:?}");
        assert_eq!(scratch.stick().exists(), is_there);
        let status = backup.status()?;
        assert_eq!(status.last_good.as_ref(), Some(&good));
        let problem = status.problem.ok_or("no problem")?;
        assert_eq!(problem.what, error.to_string());
        // It is one problem, for as long as it lasts.
        assert_eq!(*since.get_or_insert(problem.since), problem.since);
        assert_eq!(problem.tried > problem.since, is_there);
    }
    assert_eq!(names(&scratch.stick())?, [""; 0]);
    fs::remove_dir(scratch.stick())?;
    fs::rename(&away, scratch.stick())?;
    backup.make()?;
    assert_eq!(backup.status()?.problem, None);
    assert_eq!(copies(&scratch.stick())?.len(), 2);
    Ok(())
}

/// Otherwise the one home would remove the copies of the other.
#[test]
fn two_homes_do_not_share_a_folder() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    backup.make()?;
    let other = small_home()?;
    let neighbour = Backup::new(other.home(), about());
    let error = neighbour.choose(&scratch.stick()).err();
    assert!(
        matches!(error, Some(BackupError::OtherHome { .. })),
        "{error:?}"
    );
    neighbour.choose(&other.stick())?;
    // Somebody swaps the sticks.
    fs::rename(scratch.stick(), scratch.path().join("away"))?;
    fs::rename(other.stick(), scratch.stick())?;
    let error = backup.make().err();
    assert!(
        matches!(error, Some(BackupError::OtherHome { .. })),
        "{error:?}"
    );
    Ok(())
}

#[test]
fn a_folder_that_cannot_be_the_place_is_refused() -> TestResult {
    let scratch = small_home()?;
    let backup = Backup::new(scratch.home(), about());
    fs::create_dir(scratch.home().join("copies"))?;
    let inside = backup.choose(&scratch.home().join("copies")).err();
    assert!(
        matches!(inside, Some(BackupError::InsideHome { .. })),
        "{inside:?}"
    );
    let missing = backup.choose(&scratch.path().join("missing")).err();
    assert!(
        matches!(missing, Some(BackupError::NotThere { .. })),
        "{missing:?}"
    );
    let file = backup
        .choose(&scratch.home().join("portal-sign-in.txt"))
        .err();
    assert!(file.is_some());
    // Nothing has been chosen, and no key was made up for nobody.
    assert!(!scratch.home().join("backup.json").exists());
    // The person hears that this is no help when the card breaks.
    assert!(backup.choose(&scratch.stick())?.is_on_the_same_disk);
    Ok(())
}

#[test]
fn a_folder_without_rights_is_said_and_the_copies_in_it_stay() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let good = backup.make()?;
    fs::set_permissions(scratch.stick(), fs::Permissions::from_mode(0o500))?;
    let result = backup.make();
    fs::set_permissions(scratch.stick(), fs::Permissions::from_mode(0o700))?;
    // The user root may write everywhere.
    if let Err(error) = result {
        assert!(matches!(error, BackupError::Place { .. }), "{error:?}");
        assert_eq!(copies(&scratch.stick())?, [good.name.as_str()]);
        assert_eq!(names(&scratch.stick())?.len(), 2);
    }
    check(&file_of(&good), &key, "1.4.0")?;
    Ok(())
}

/// A copy every noon, of which the last of each of two days is to stay. Those of
/// the last two days always do, and what a person has put there as well.
#[test]
fn copies_that_are_too_many_go_from_the_stick() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    backup.keep(Keep {
        daily: 2,
        weekly: 0,
        monthly: 0,
    })?;
    let hands = TestClock::at(datetime!(2027-06-01 12:00 UTC));
    let backup = backup.by_clock(hands.clock().in_zone("UTC")?);
    let by_hand = scratch.stick().join("cave-home-before-the-holidays.age");
    write(&by_hand, "mine")?;
    let mut made = Vec::new();
    for _ in 0..5 {
        made.push(backup.make()?.name);
        hands.pass(Duration::from_secs(24 * 3_600));
    }
    let mut expected = made.split_off(3);
    expected.push("cave-home-before-the-holidays.age".to_owned());
    assert_eq!(copies(&scratch.stick())?, expected);
    Ok(())
}

/// A stick that does not keep what it is given, without an error.
struct WornOut(PathBuf);

impl Part for WornOut {
    fn name(&self) -> &'static str {
        "the test"
    }

    fn owns(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    /// While the copy is written, one bit of what is on the stick changes.
    fn copy(&self, into: &mut Copying<'_>) -> Result<(), BackupError> {
        into.file(Path::new("large"), 0o600, 400_000, &mut io::repeat(1))?;
        let change = || -> io::Result<()> {
            let stick = OpenOptions::new().read(true).write(true).open(&self.0)?;
            let mut byte = [0];
            stick.read_exact_at(&mut byte, 100_000)?;
            stick.write_all_at(&[byte[0] ^ 1], 100_000)
        };
        change().map_err(|reason| BackupError::Unreadable {
            path: self.0.clone(),
            reason,
        })
    }
}

#[test]
fn a_copy_that_the_stick_has_not_kept_is_noticed_at_once() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    let good = backup.make()?;
    let part = WornOut(scratch.stick().join("unfinished-copy.part"));
    let error = backup.with_part(Arc::new(part)).make().err();
    assert!(
        matches!(error, Some(BackupError::NotAsWritten { .. })),
        "{error:?}"
    );
    assert_eq!(copies(&scratch.stick())?, [good.name.as_str()]);
    assert_eq!(names(&scratch.stick())?.len(), 2);
    Ok(())
}

/// The old key opens the old copies, the new one the new copies.
#[test]
fn a_new_key_is_for_the_copies_from_then_on() -> TestResult {
    let scratch = small_home()?;
    let (backup, old) = chosen(&scratch)?;
    let before = file_of(&backup.make()?);
    let new = backup.new_key()?;
    let after = file_of(&backup.make()?);
    check(&before, &old, "1.4.0")?;
    check(&after, &new, "1.4.0")?;
    assert!(check(&after, &old, "1.4.0").is_err());
    assert!(check(&before, &new, "1.4.0").is_err());
    Ok(())
}

/// The key is shown to the person and kept nowhere.
#[test]
fn the_key_is_in_no_file() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    backup.make()?;
    let key = key.for_the_age_tool();
    for (name, (mode, content)) in crate::support::tree(scratch.path())? {
        let content = content.unwrap_or_default();
        let content = String::from_utf8_lossy(&content).to_uppercase();
        assert!(
            !content.contains(&key[20..40]),
            "{}",
            name.to_string_lossy()
        );
        if name.to_string_lossy().contains("backup") {
            assert_eq!(mode, 0o600, "{}", name.to_string_lossy());
        }
    }
    Ok(())
}

#[test]
fn settings_that_are_damaged_or_newer_are_said_and_left_alone() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    let file = scratch.home().join("backup.json");
    let good = fs::read_to_string(&file)?;
    for (content, is_newer) in [
        ("{".to_owned(), false),
        (good.replacen("\"version\": 1", "\"version\": 2", 1), true),
    ] {
        write(&file, &content)?;
        for error in [backup.make().err(), backup.choose(&scratch.stick()).err()] {
            let error = error.ok_or("taken")?;
            assert_eq!(matches!(error, BackupError::NewerSettings { .. }), is_newer);
            assert_eq!(
                matches!(error, BackupError::DamagedSettings { .. }),
                !is_newer
            );
        }
        assert_eq!(fs::read_to_string(&file)?, content);
    }
    Ok(())
}
