// SPDX-License-Identifier: Apache-2.0
//! Where the copies are.

use crate::support::{TestResult, about, chosen, copies, file_of, names, small_home, write};
use cave_home_backup::{Backup, BackupError, Copying, Keep, Kind, Part, check};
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

/// Somebody chooses the place as root, and at night the home is on its own. It is
/// asked beforehand, and leaves nothing on the stick.
#[test]
fn the_home_can_say_whether_it_can_write_there() -> TestResult {
    let scratch = small_home()?;
    let nobody = Backup::new(scratch.home(), about());
    let error = nobody.can_write().err();
    assert!(
        matches!(error, Some(BackupError::NoPlaceChosen)),
        "{error:?}"
    );
    let (backup, _) = chosen(&scratch)?;
    backup.can_write()?;
    assert_eq!(names(&scratch.stick())?, ["about-these-copies.txt"]);
    // It is no copy, and says nothing about them.
    assert_eq!(backup.status()?, cave_home_backup::Status::default());
    let away = scratch.path().join("away");
    fs::rename(scratch.stick(), &away)?;
    let error = backup.can_write().err().ok_or("it can")?;
    assert_eq!(error.kind(), Kind::NotThere);
    fs::rename(&away, scratch.stick())?;
    fs::set_permissions(scratch.stick(), fs::Permissions::from_mode(0o500))?;
    let result = backup.can_write();
    fs::set_permissions(scratch.stick(), fs::Permissions::from_mode(0o700))?;
    // The user root may write everywhere.
    if let Err(error) = result {
        assert_eq!(error.kind(), Kind::NotAllowed, "{error}");
    }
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

/// Copies without the history do not take the place of the last one that has it,
/// however many nights pass until somebody reads what is said.
#[test]
fn the_last_copy_that_lacks_nothing_stays() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let hands = TestClock::at(datetime!(2027-01-10 12:00 UTC));
    let backup = backup.by_clock(hands.clock().in_zone("UTC")?);
    let history = scratch.home().join("history");
    let away = scratch.path().join("history");
    let mut last = String::new();
    for night in 0..60 {
        if night == 10 {
            fs::rename(&history, &away)?;
            std::os::unix::fs::symlink("nowhere", &history)?;
        }
        let made = backup.make()?;
        if night < 10 {
            last = made.name;
        }
        hands.pass(Duration::from_secs(24 * 3_600));
    }
    let there = copies(&scratch.stick())?;
    assert!(there.contains(&last), "{last}: {there:?}");
    assert!(there.len() < 20, "{there:?}");
    let whole = check(&scratch.stick().join(&last), &key, "1.4.0")?;
    assert_eq!(whole.left_out, [""; 0]);

    // What is known about it is lost: then nothing goes.
    fs::remove_file(scratch.home().join("backup-status.json"))?;
    hands.pass(Duration::from_secs(400 * 24 * 3_600));
    backup.make()?;
    assert_eq!(copies(&scratch.stick())?.len(), there.len() + 1);
    // And with the history the old ones go again.
    fs::remove_file(&history)?;
    fs::rename(&away, &history)?;
    hands.pass(Duration::from_secs(72 * 3_600));
    backup.make()?;
    assert!(copies(&scratch.stick())?.len() < there.len());
    Ok(())
}

/// Nobody knows which copy lacks nothing, and few are to be kept.
#[test]
fn the_newest_copy_stays_whatever_is_said() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    let hands = TestClock::at(datetime!(2027-01-10 12:00 UTC));
    let backup = backup.by_clock(hands.clock().in_zone("UTC")?);
    let old = backup.make()?.name;
    hands.pass(Duration::from_secs(3_600));
    let newest = backup.make()?.name;
    fs::remove_file(scratch.home().join("backup-status.json"))?;
    hands.pass(Duration::from_secs(100 * 3_600));
    let gone = backup.keep(Keep {
        daily: 0,
        weekly: 0,
        monthly: 0,
    })?;
    assert_eq!(gone, [old]);
    assert_eq!(copies(&scratch.stick())?, [newest]);
    Ok(())
}

/// A home that was restored onto a second computer has the same number, and
/// both may write to the same folder in the same minute.
#[test]
fn two_hubs_with_the_same_home_do_not_disturb_each_other() -> TestResult {
    let scratch = small_home()?;
    let (one, key) = chosen(&scratch)?;
    let second = scratch.path().join("second");
    crate::support::restore_to(&second, &file_of(&one.make()?), &key)?;
    let other = Backup::new(&second, about());
    // Large enough for the two to be at it together.
    for home in [&scratch.home(), &second] {
        write(&home.join("large"), vec![1; 1_000_000])?;
    }
    for _ in 0..3 {
        let (one, other) = (one.clone(), other.clone());
        let threads = [
            std::thread::spawn(move || one.make()),
            std::thread::spawn(move || other.make()),
        ];
        for thread in threads {
            check(
                &file_of(&thread.join().map_err(|_| "ended")??),
                &key,
                "1.4.0",
            )?;
        }
    }
    assert_eq!(copies(&scratch.stick())?.len(), 7);
    assert_eq!(names(&scratch.stick())?.len(), 8);
    Ok(())
}

/// What another hub has left is removed when it is certain that it is no longer
/// at it.
#[test]
fn an_old_unfinished_copy_of_another_hub_goes() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    let left = scratch.stick().join("unfinished-copy-0123abcd.part");
    write(&left, "half")?;
    backup.make()?;
    assert!(left.exists());
    let yesterday = std::time::SystemTime::now() - Duration::from_secs(25 * 3_600);
    fs::File::options()
        .write(true)
        .open(&left)?
        .set_modified(yesterday)?;
    backup.make()?;
    assert!(!left.exists());
    Ok(())
}

/// A stick that does not keep what it is given, without an error.
struct WornOut(PathBuf);

/// The copy in `folder` that is being written.
fn unfinished(folder: &Path) -> io::Result<PathBuf> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().ends_with(".part") {
            return Ok(entry.path());
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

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
            let stick = OpenOptions::new()
                .read(true)
                .write(true)
                .open(unfinished(&self.0)?)?;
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
    let part = WornOut(scratch.stick());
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

/// A key that nobody has seen locks nothing. The choice counts when whoever
/// shows the key says that it was shown.
#[test]
fn a_choice_counts_only_when_it_is_saved() -> TestResult {
    let scratch = small_home()?;
    let backup = Backup::new(scratch.home(), about());
    let choice = backup.choosing(&scratch.stick())?;
    assert!(choice.chosen().key.is_some());
    drop(choice);
    assert_eq!(backup.place()?, None);
    assert_eq!(names(&scratch.stick())?, [""; 0]);
    let again = backup.choosing(&scratch.stick())?.save()?;
    let key = again.key.ok_or("no key")?;
    let change = backup.changing_key()?;
    drop(change);
    check(&file_of(&backup.make()?), &key, "1.4.0")?;
    let new = backup.changing_key()?.save()?.key.ok_or("no key")?;
    check(&file_of(&backup.make()?), &new, "1.4.0")?;
    Ok(())
}

/// Of two that choose at the same moment one has the key that counts, and the
/// other one hears that it has not.
#[test]
fn of_two_choices_at_once_one_counts() -> TestResult {
    let scratch = small_home()?;
    let backup = Backup::new(scratch.home(), about());
    let (one, other) = (
        backup.choosing(&scratch.stick())?,
        backup.choosing(&scratch.stick())?,
    );
    let key = one.save()?.key.ok_or("no key")?;
    assert!(matches!(other.save().err(), Some(BackupError::Busy)));
    check(&file_of(&backup.make()?), &key, "1.4.0")?;
    Ok(())
}

/// The paper has the day on it as well.
#[test]
fn the_day_of_the_key_is_known() -> TestResult {
    let scratch = small_home()?;
    let hands = TestClock::at(datetime!(2027-06-01 12:00 UTC));
    let backup = Backup::new(scratch.home(), about()).by_clock(hands.clock().in_zone("UTC")?);
    assert_eq!(backup.key_day()?, None);
    backup.choose(&scratch.stick())?;
    assert_eq!(backup.key_day()?.as_deref(), Some("1 June 2027"));
    hands.pass(Duration::from_secs(48 * 3_600));
    backup.choose(&scratch.stick())?;
    assert_eq!(backup.key_day()?.as_deref(), Some("1 June 2027"));
    backup.new_key()?;
    assert_eq!(backup.key_day()?.as_deref(), Some("3 June 2027"));
    Ok(())
}

/// The first version of the two files, which homes and copies have: nobody
/// knows of which day the key is, and everything else goes on.
#[test]
fn files_of_the_first_version_are_read() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let good = backup.make()?;
    for name in ["backup.json", "backup-status.json"] {
        let file = scratch.home().join(name);
        let mut now: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
        now["version"] = 1.into();
        if let Some(fields) = now.as_object_mut() {
            fields.remove("key_made");
        }
        let made = now
            .get_mut("last_good")
            .and_then(|made| made.as_object_mut());
        made.map(|made| made.remove("left_out"));
        write(&file, now.to_string())?;
    }
    assert_eq!(backup.key_day()?, None);
    assert_eq!(backup.status()?.last_good, Some(good));
    check(&file_of(&backup.make()?), &key, "1.4.0")?;
    Ok(())
}

/// A home that was updated knows what was wrong before, and what the word for it
/// is when the next copy is made.
#[test]
fn a_status_without_the_word_for_its_problem_is_read() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    let away = scratch.path().join("away");
    fs::rename(scratch.stick(), &away)?;
    assert!(backup.make().is_err());
    let file = scratch.home().join("backup-status.json");
    let mut now: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
    assert_eq!(
        (&now["version"], &now["problem"]["kind"]),
        (&4.into(), &"not_there".into())
    );
    now["version"] = 3.into();
    now["problem"]
        .as_object_mut()
        .ok_or("no problem")?
        .remove("kind");
    write(&file, now.to_string())?;
    let problem = backup.status()?.problem.ok_or("no problem")?;
    assert_eq!(problem.kind, Kind::Other);
    assert!(
        problem.what.contains("plug the stick in"),
        "{}",
        problem.what
    );
    // A home that needs none of what is new writes what an older program reads.
    fs::rename(&away, scratch.stick())?;
    backup.make()?;
    let now: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
    assert_eq!(now["version"], 3);
    Ok(())
}

/// What this makes in the folder of the home is made there and nowhere else.
#[test]
fn a_link_in_the_place_of_its_own_files_is_not_followed() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    let other = scratch.path().join("other");
    write(&other, "mine")?;
    let lock = scratch.home().join(".backup.lock");
    fs::remove_file(&lock)?;
    std::os::unix::fs::symlink(&other, &lock)?;
    assert!(backup.make().is_err());
    fs::remove_file(&lock)?;
    std::os::unix::fs::symlink(scratch.path().join("new"), &lock)?;
    assert!(backup.make().is_err());
    assert!(!scratch.path().join("new").exists());
    fs::remove_file(&lock)?;
    backup.make()?;
    assert_eq!(fs::read(&other)?, b"mine");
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
        (good.replacen("\"version\": 2", "\"version\": 3", 1), true),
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
