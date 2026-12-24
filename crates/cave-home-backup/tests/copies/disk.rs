// SPDX-License-Identifier: Apache-2.0
//! Disks that are full, and a home that is larger than the memory.
//!
//! A disk of a certain size is a `tmpfs`, which only root can mount. Without
//! that the tests of a full disk say so and end; `src/copying.rs` tests the
//! same with a disk that is made up.

use crate::support::{
    Scratch, TestResult, chosen, copies, file_of, home_tree, names, order, small_home, tree, write,
};
use cave_home_backup::{Backup, BackupError, Keep, check};
use cave_home_hub::TestClock;
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use time::macros::datetime;

/// A disk of its own at a folder, until this is dropped.
struct Disk(PathBuf);

impl Disk {
    fn at(path: &Path, size: &str) -> Option<Self> {
        let options = format!("size={size},mode=0700");
        let mounted = Command::new("mount")
            .args(["-t", "tmpfs", "-o", &options, "tmpfs"])
            .arg(path)
            .output();
        if mounted.is_ok_and(|output| output.status.success()) {
            return Some(Self(path.to_owned()));
        }
        eprintln!("nothing can be mounted here: not tested");
        None
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = Command::new("umount").arg("-l").arg(&self.0).status();
    }
}

#[test]
fn a_full_stick_is_said_and_the_last_copy_stays() -> TestResult {
    let scratch = small_home()?;
    let Some(_disk) = Disk::at(&scratch.stick(), "2m") else {
        return Ok(());
    };
    let backup = Backup::new(scratch.home(), crate::support::about());
    let chosen = backup.choose(&scratch.stick())?;
    assert!(!chosen.is_on_the_same_disk);
    let key = chosen.key.ok_or("no key")?;
    let good = backup.make()?;
    write(&scratch.home().join("large"), vec![1; 3_000_000])?;
    for _ in 0..3 {
        let error = backup.make().err().ok_or("made")?;
        assert!(matches!(error, BackupError::Full { .. }), "{error:?}");
        assert_eq!(copies(&scratch.stick())?, [good.name.as_str()]);
        assert_eq!(names(&scratch.stick())?.len(), 2, "something is left");
        let status = backup.status()?;
        assert_eq!(status.problem.ok_or("no problem")?.what, error.to_string());
    }
    check(&file_of(&good), &key, "1.4.0")?;
    fs::remove_file(scratch.home().join("large"))?;
    backup.make()?;
    assert_eq!(backup.status()?.problem, None);
    Ok(())
}

/// Old copies go only after a new one, so somebody has to make room, and hears
/// which file can go.
#[test]
fn a_full_stick_names_the_copy_that_can_go() -> TestResult {
    let scratch = small_home()?;
    let Some(_disk) = Disk::at(&scratch.stick(), "2m") else {
        return Ok(());
    };
    let hands = TestClock::at(datetime!(2027-06-01 12:00 UTC));
    let (backup, _) = chosen(&scratch)?;
    let backup = backup.by_clock(hands.clock().in_zone("UTC")?);
    let mut made = Vec::new();
    for _ in 0..4 {
        made.push(backup.make()?.name);
        hands.pass(Duration::from_secs(24 * 3_600));
    }
    write(&scratch.home().join("large"), vec![1; 3_000_000])?;
    let error = backup.make().err().ok_or("made")?;
    assert!(
        matches!(error, BackupError::FullOfCopies { .. }),
        "{error:?}"
    );
    let said = error.to_string();
    assert!(
        said.contains(&made[0]) && said.contains("backup keep"),
        "{said}"
    );
    let gone = backup.keep(Keep {
        daily: 1,
        weekly: 0,
        monthly: 0,
    })?;
    // The newest is of yesterday, the one before that is two days old.
    assert_eq!(gone, made[..3]);
    assert_eq!(copies(&scratch.stick())?, made[3..]);
    Ok(())
}

/// The folder is there without its disk, and has nothing that says it is the
/// place for the copies.
#[test]
fn an_unmounted_disk_is_noticed_and_nothing_is_written_below_it() -> TestResult {
    let scratch = small_home()?;
    let Some(disk) = Disk::at(&scratch.stick(), "2m") else {
        return Ok(());
    };
    let (backup, _) = chosen(&scratch)?;
    backup.make()?;
    drop(disk);
    let error = backup.make().err();
    assert!(
        matches!(error, Some(BackupError::NotThere { .. })),
        "{error:?}"
    );
    assert_eq!(names(&scratch.stick())?, [""; 0]);
    Ok(())
}

/// The new card is smaller than the home.
#[test]
fn a_restore_onto_a_full_disk_leaves_it_as_it_was() -> TestResult {
    let scratch = small_home()?;
    write(&scratch.home().join("large"), vec![1; 3_000_000])?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let card = scratch.path().join("card");
    fs::create_dir(&card)?;
    let Some(_disk) = Disk::at(&card, "2m") else {
        return Ok(());
    };
    let to = card.join("home");
    write(&to.join("names-and-rooms.json"), "before")?;
    let before = tree(&card)?;
    let error = order(&to, &file, &key, true).run().err();
    assert!(matches!(error, Some(BackupError::Full { .. })), "{error:?}");
    assert_eq!(tree(&card)?, before);
    Ok(())
}

/// Two folders change places in one step, and a disk cannot do that with
/// itself.
#[test]
fn a_data_folder_that_is_a_disk_is_refused_with_a_way_out() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let card = scratch.path().join("card");
    fs::create_dir(&card)?;
    let Some(_disk) = Disk::at(&card, "2m") else {
        return Ok(());
    };
    let error = order(&card, &file, &key, false)
        .run()
        .err()
        .ok_or("restored")?;
    assert!(matches!(error, BackupError::OwnDisk { .. }), "{error:?}");
    assert_eq!(names(&card)?, [""; 0]);
    order(&card.join("home"), &file, &key, false).run()?;
    assert_eq!(tree(&card.join("home"))?, home_tree(&scratch.home())?);
    Ok(())
}

fn most_memory() -> TestResult<u64> {
    let status = fs::read_to_string("/proc/self/status")?;
    let line = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
    let kilobytes = line.ok_or("no VmHWM")?.trim().trim_end_matches(" kB");
    Ok(kilobytes.parse::<u64>()? * 1024)
}

const WHAT: &str = "CAVE_HOME_BACKUP_TEST_LARGE";

/// Run by [`a_large_home_needs_little_memory`] as a program of its own, so that
/// nothing else counts.
#[test]
fn the_program_with_a_large_home() -> TestResult {
    if std::env::var_os(WHAT).is_none() {
        return Ok(());
    }
    let scratch: Scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    // Once with little: the kernel counts the program itself as well, as soon as
    // a part of it is needed. Here it is about what a large home needs more.
    let copy = file_of(&backup.make()?);
    order(&scratch.path().join("first"), &copy, &key, false).run()?;
    let mut file = fs::File::create(scratch.home().join("history/detail-1"))?;
    // More than any part of a file that is read in one go.
    let megabyte = vec![5; 1_000_000];
    for _ in 0..8 {
        file.write_all(&megabyte)?;
    }
    file.seek(SeekFrom::Start(0))?;
    drop(megabyte);
    let before = most_memory()?;
    let copy = file_of(&backup.make()?);
    order(&scratch.path().join("new"), &copy, &key, false).run()?;
    let more = most_memory()? - before;
    assert!(more < 1_000_000, "{more} bytes");
    Ok(())
}

/// `examples/much.rs` does the same with a gigabyte.
#[test]
fn a_large_home_needs_little_memory() -> TestResult {
    let output = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "disk::the_program_with_a_large_home",
            "--nocapture",
        ])
        .env(WHAT, "1")
        .output()?;
    assert!(output.status.success(), "{output:?}");
    Ok(())
}
