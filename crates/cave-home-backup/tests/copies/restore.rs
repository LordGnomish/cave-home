// SPDX-License-Identifier: Apache-2.0
//! The way back.

use crate::support::{
    TestResult, chosen, file_of, home_tree, names, order, restore_to, small_home, tree, write,
};
use cave_home_backup::{BackupError, clear_up};
use cave_home_hub::DataFolder;
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[test]
fn a_home_that_is_there_stays_unless_somebody_says_so() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let copied = home_tree(&scratch.home())?;
    write(&scratch.home().join("names-and-rooms.json"), "later")?;
    let later = tree(&scratch.home())?;

    let home = scratch.home();
    let refused = order(&home, &file, &key, false)
        .run()
        .err()
        .ok_or("restored")?;
    assert!(
        matches!(refused, BackupError::NotEmpty { .. }),
        "{refused:?}"
    );
    assert_eq!(tree(&home)?, later);

    let restored = order(&home, &file, &key, true).run()?;
    assert_eq!(tree(&home)?, copied);
    let aside = restored.kept_aside.ok_or("nothing was kept")?;
    assert_eq!(tree(&aside)?, later);
    let mut there = vec![
        "home".to_owned(),
        "stick".to_owned(),
        aside.file_name().ok_or("no name")?.to_string_lossy().into(),
    ];
    there.sort();
    assert_eq!(names(scratch.path())?, there);

    // And once more: the one before is kept as well.
    let again = order(&home, &file, &key, true).run()?;
    assert_ne!(again.kept_aside.ok_or("nothing was kept")?, aside);
    assert_eq!(tree(&aside)?, later);
    Ok(())
}

/// The power has failed right after the old and the new home have changed
/// places: the old one is still where the new one was put together.
#[test]
fn an_old_home_that_an_interrupted_attempt_has_left_is_put_aside() -> TestResult {
    // A note about another folder, and one that nobody can read.
    for note in [r#"{"device":1,"number":1}"#, "{"] {
        let scratch = small_home()?;
        let (backup, key) = chosen(&scratch)?;
        let file = file_of(&backup.make()?);
        let left = scratch.path().join(".home.restoring");
        write(&left.join("home/names-and-rooms.json"), "from before")?;
        write(&left.join("ready.json"), note)?;
        fs::set_permissions(&left, fs::Permissions::from_mode(0o700))?;
        let refused = order(&scratch.home(), &file, &key, true).run()?;
        assert!(refused.kept_aside.is_some());
        assert!(!left.exists());
        let mut kept = Vec::new();
        for name in names(scratch.path())? {
            if name.starts_with("home.before-") {
                let file = scratch.path().join(name).join("names-and-rooms.json");
                kept.push(fs::read_to_string(file)?);
            }
        }
        kept.sort();
        assert_eq!(kept, ["from before", r#"{"version":1}"#]);
    }
    Ok(())
}

/// Once the new home is in its place it is there, whatever comes after that. The
/// name for the old one is too long for the disk here.
#[test]
fn a_home_that_is_in_its_place_is_restored() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let to = scratch.path().join("h".repeat(240));
    write(&to.join("names-and-rooms.json"), "before")?;
    let old = tree(&to)?;
    let restored = order(&to, &file, &key, true).run()?;
    assert_eq!(tree(&to)?, home_tree(&scratch.home())?);
    assert_eq!(tree(&restored.kept_aside.ok_or("nothing was kept")?)?, old);
    assert!(restored.warning.is_some());
    Ok(())
}

/// In a folder where everybody may write, somebody else may have been first.
#[test]
fn a_folder_of_somebody_else_is_not_worked_in() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let to = scratch.path().join("new");
    let workshop = scratch.path().join(".new.restoring");
    let refused = |what: &str| -> TestResult {
        let error = order(&to, &file, &key, false).run().err();
        assert!(
            matches!(error, Some(BackupError::NotOurs { .. })),
            "{what}: {error:?}"
        );
        assert!(!to.exists(), "{what}");
        Ok(())
    };
    fs::create_dir(&workshop)?;
    fs::set_permissions(&workshop, fs::Permissions::from_mode(0o770))?;
    refused("open to others")?;
    fs::remove_dir(&workshop)?;
    let elsewhere = scratch.path().join("elsewhere");
    fs::create_dir(&elsewhere)?;
    fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o700))?;
    std::os::unix::fs::symlink(&elsewhere, &workshop)?;
    refused("a link")?;
    assert_eq!(names(&elsewhere)?, [""; 0]);
    fs::remove_file(&workshop)?;
    fs::create_dir(&workshop)?;
    fs::set_permissions(&workshop, fs::Permissions::from_mode(0o700))?;
    if std::os::unix::fs::chown(&workshop, Some(4711), None).is_ok() {
        refused("of another user")?;
    }
    Ok(())
}

/// Two attempts at once would put their homes together in the same place.
#[test]
fn one_home_is_restored_at_a_time() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let workshop = scratch.path().join(".new.restoring");
    fs::create_dir(&workshop)?;
    fs::set_permissions(&workshop, fs::Permissions::from_mode(0o700))?;
    // This is all that another attempt does before it begins.
    let other = fs::File::open(&workshop)?;
    rustix::fs::flock(&other, rustix::fs::FlockOperation::LockExclusive)?;
    let to = scratch.path().join("new");
    let error = order(&to, &file, &key, false).run().err();
    assert!(matches!(error, Some(BackupError::Busy)), "{error:?}");
    assert!(!to.exists());
    drop(other);
    restore_to(&to, &file, &key)?;
    Ok(())
}

/// What an attempt has left that did not come so far is of no use.
#[test]
fn half_a_home_that_an_interrupted_attempt_has_left_goes() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let left = scratch.path().join(".new.restoring");
    write(&left.join("home/names-and-rooms.json"), "half")?;
    fs::set_permissions(&left, fs::Permissions::from_mode(0o700))?;
    restore_to(&scratch.path().join("new"), &file, &key)?;
    assert_eq!(names(scratch.path())?, ["home", "new", "stick"]);
    Ok(())
}

/// The next start of the home clears up, or the next restore, and both say it.
#[test]
fn what_an_interrupted_attempt_has_left_is_cleared_and_said() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let home = scratch.home();
    let left = scratch.path().join(".home.restoring");
    let leave = |note: Option<&str>| -> TestResult {
        write(&left.join("home/names-and-rooms.json"), "from before")?;
        if let Some(note) = note {
            write(&left.join("ready.json"), note)?;
        }
        fs::set_permissions(&left, fs::Permissions::from_mode(0o700))?;
        Ok(())
    };
    let running = DataFolder::take(home.clone())?;
    assert_eq!(clear_up(&home)?, None);

    // Half a new home is of no use to anybody.
    leave(None)?;
    let cleared = clear_up(&home)?.ok_or("nothing was cleared")?;
    assert_eq!(cleared.kept_aside, None);
    assert!(cleared.to_string().contains("interrupted"), "{cleared}");
    assert_eq!(names(scratch.path())?, ["home", "stick"]);

    // The one from before is somebody's home.
    leave(Some("{"))?;
    let cleared = clear_up(&home)?.ok_or("nothing was cleared")?;
    let aside = cleared.kept_aside.clone().ok_or("nothing was kept")?;
    assert!(
        cleared.to_string().contains(&*aside.to_string_lossy()),
        "{cleared}"
    );
    let kept = fs::read_to_string(aside.join("names-and-rooms.json"))?;
    assert_eq!(kept, "from before");
    assert!(!left.exists());
    drop(running);

    leave(None)?;
    let restored = order(&home, &file, &key, true).run()?;
    assert!(restored.cleared.is_some());
    let restored = order(&home, &file, &key, true).run()?;
    assert_eq!(restored.cleared, None);
    Ok(())
}

/// Somebody is restoring a home at this moment, or has done it as root.
#[test]
fn what_is_not_to_be_cleared_stays() -> TestResult {
    let scratch = small_home()?;
    let left = scratch.path().join(".home.restoring");
    write(&left.join("home/names-and-rooms.json"), "half")?;
    fs::set_permissions(&left, fs::Permissions::from_mode(0o700))?;
    let other = fs::File::open(&left)?;
    rustix::fs::flock(&other, rustix::fs::FlockOperation::LockExclusive)?;
    let error = clear_up(&scratch.home()).err();
    assert!(matches!(error, Some(BackupError::Busy)), "{error:?}");
    drop(other);
    fs::set_permissions(&left, fs::Permissions::from_mode(0o770))?;
    let error = clear_up(&scratch.home()).err();
    assert!(
        matches!(error, Some(BackupError::NotOurs { .. })),
        "{error:?}"
    );
    assert!(left.join("home/names-and-rooms.json").exists());
    Ok(())
}

/// The installer has made the folder already.
#[test]
fn an_empty_folder_is_a_fresh_one_and_keeps_its_permissions() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let to = scratch.path().join("new");
    fs::create_dir(&to)?;
    // A new file system comes with this one.
    fs::create_dir(to.join("lost+found"))?;
    fs::set_permissions(&to, fs::Permissions::from_mode(0o750))?;
    restore_to(&to, &file, &key)?;
    assert_eq!(tree(&to)?, home_tree(&scratch.home())?);
    assert_eq!(fs::metadata(&to)?.permissions().mode() & 0o777, 0o750);
    Ok(())
}

#[test]
fn the_folders_above_are_made() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let to = scratch.path().join("var/lib/new");
    restore_to(&to, &file, &key)?;
    assert_eq!(tree(&to)?, home_tree(&scratch.home())?);
    Ok(())
}

#[test]
fn a_home_that_runs_is_not_replaced() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let running = DataFolder::take(scratch.home())?;
    let before = tree(&scratch.home())?;
    let error = order(&scratch.home(), &file, &key, true).run().err();
    assert!(
        matches!(error, Some(BackupError::Running { .. })),
        "{error:?}"
    );
    assert_eq!(tree(&scratch.home())?, before);
    drop(running);
    order(&scratch.home(), &file, &key, true).run()?;
    Ok(())
}

/// The service has its folder behind a link when systemd makes up its user.
#[test]
fn a_folder_behind_a_link_is_replaced_and_the_link_stays() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let real = scratch.path().join("private/new");
    fs::create_dir_all(&real)?;
    let link = scratch.path().join("new");
    std::os::unix::fs::symlink(&real, &link)?;
    restore_to(&link, &file, &key)?;
    assert!(fs::symlink_metadata(&link)?.is_symlink());
    assert_eq!(tree(&real)?, home_tree(&scratch.home())?);
    Ok(())
}

/// The restored home belongs to whom the folder belonged, whoever restores.
#[test]
fn the_owner_of_the_folder_owns_what_is_in_it() -> TestResult {
    use std::os::unix::fs::{MetadataExt, chown};
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let to = scratch.path().join("new");
    fs::create_dir(&to)?;
    if chown(&to, Some(4711), Some(4712)).is_err() {
        // Only root can give a folder to somebody else.
        return Ok(());
    }
    restore_to(&to, &file, &key)?;
    for name in ["", "history", "history/log-1", "names-and-rooms.json"] {
        let about = fs::metadata(to.join(name))?;
        assert_eq!((about.uid(), about.gid()), (4711, 4712), "{name}");
    }
    Ok(())
}

/// The home that comes back goes on with its copies, on the same stick and with
/// the same key.
#[test]
fn a_restored_home_goes_on_with_its_copies() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let to = scratch.path().join("new");
    restore_to(&to, &file, &key)?;
    let backup = cave_home_backup::Backup::new(&to, crate::support::about());
    assert_eq!(backup.status()?.last_good, None);
    let made = backup.make()?;
    assert_eq!(made.folder, scratch.stick());
    cave_home_backup::check(&file_of(&made), &key, "1.4.0")?;
    // It is no news for the person that there is a key.
    assert!(backup.choose(&scratch.stick())?.key.is_none());
    Ok(())
}
