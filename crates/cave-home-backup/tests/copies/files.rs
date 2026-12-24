// SPDX-License-Identifier: Apache-2.0
//! What of the data folder is in a copy.

use crate::support::{TestResult, chosen, file_of, home_tree, restore_to, small_home, tree, write};
use cave_home_backup::{Backup, BackupError, Contents, check};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn has(contents: &Contents, name: &str) -> bool {
    contents
        .items
        .iter()
        .any(|item| item.path == Path::new(name))
}

#[test]
fn a_home_comes_back_as_it_was() -> TestResult {
    let scratch = small_home()?;
    let home = scratch.home();
    fs::create_dir(home.join("empty"))?;
    write(&home.join("rules.yaml"), "- alias: evening\n")?;
    fs::set_permissions(home.join("rules.yaml"), fs::Permissions::from_mode(0o644))?;
    let last_year = UNIX_EPOCH + Duration::from_secs(1_770_000_000);
    fs::File::open(home.join("rules.yaml"))?.set_modified(last_year)?;
    write(&home.join("nothing"), "")?;
    let (backup, key) = chosen(&scratch)?;
    let made = backup.make()?;

    let to = scratch.path().join("new");
    let restored = restore_to(&to, &file_of(&made), &key)?;
    assert_eq!(tree(&to)?, home_tree(&home)?);
    assert_eq!(restored.kept_aside, None);
    assert_eq!(fs::metadata(&to)?.permissions().mode() & 0o777, 0o700);
    // When a file was changed last is a thing to know about it as well, to the
    // second.
    assert_eq!(fs::metadata(to.join("rules.yaml"))?.modified()?, last_year);
    Ok(())
}

#[test]
fn a_copy_says_what_is_in_it() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let made = backup.make()?;
    let contents = check(&file_of(&made), &key, "1.4.0")?;
    assert_eq!(contents.home, "Our home");
    assert_eq!(contents.program, "1.4.0");
    assert_eq!(contents.made, made.made);
    let log = contents
        .items
        .iter()
        .find(|item| item.path == Path::new("history/log-1"))
        .ok_or("no log")?;
    assert_eq!(log.bytes, 20_000);
    // Of twenty thousand bytes with the value 7, by `sha256sum`.
    assert_eq!(
        log.sha256.as_deref(),
        Some("4694a5cff651ca6fe86b284bd62a25430d8402d26dd64d2b104e7a97a484e806")
    );
    Ok(())
}

/// Names that a person, another system or a mistake has given.
#[test]
fn odd_names_come_back_too() -> TestResult {
    let scratch = small_home()?;
    let home = scratch.home();
    let long = "x".repeat(255);
    let names: [&[u8]; 10] = [
        "Türkçe adı ışık.txt".as_bytes(),
        b"two\nlines",
        b" blank ",
        b"-rf",
        b"back\\slash",
        b"\xff\xfe not text",
        b"...",
        b"quote\"'",
        b"hex:00",
        long.as_bytes(),
    ];
    for name in names {
        write(&home.join(OsStr::from_bytes(name)), name)?;
    }
    let deep = home.join(&long).with_file_name("deep").join(&long);
    write(&deep.join(&long).join("end"), "deep")?;
    let (backup, key) = chosen(&scratch)?;
    let made = backup.make()?;
    let to = scratch.path().join("new");
    restore_to(&to, &file_of(&made), &key)?;
    assert_eq!(tree(&to)?, home_tree(&home)?);
    Ok(())
}

/// Sockets, pipes, what can be made again, and what somebody is just writing.
#[test]
fn what_is_not_needed_is_left_out() -> TestResult {
    let scratch = small_home()?;
    let home = scratch.home();
    let _socket = UnixListener::bind(home.join("socket"))?;
    write(&home.join(".names-and-rooms.json.unfinished"), "{")?;
    write(&home.join("history/unfinished-7"), "half")?;
    write(
        &home.join("pictures/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )?;
    write(&home.join("pictures/one.jpg"), "again")?;
    symlink("nowhere", home.join("dangling"))?;
    let made = std::process::Command::new("mkfifo")
        .arg(home.join("pipe"))
        .status()?;
    assert!(made.success());

    let (backup, key) = chosen(&scratch)?;
    let backup = backup.leaving_out("rules-of-yesterday");
    write(&home.join("rules-of-yesterday"), "old")?;
    let made = backup.make()?;
    let contents = check(&file_of(&made), &key, "1.4.0")?;
    for name in [
        "socket",
        "pipe",
        "dangling",
        ".names-and-rooms.json.unfinished",
        "history/unfinished-7",
        "pictures",
        "pictures/one.jpg",
        "rules-of-yesterday",
        "backup-status.json",
        ".backup.lock",
    ] {
        assert!(!has(&contents, name), "{name}");
    }
    assert!(has(&contents, "names-and-rooms.json"));
    // Where the next copies go is a part of the home.
    assert!(has(&contents, "backup.json"));
    Ok(())
}

/// The history may be on another disk. Its content is in the copy, not the way
/// to a disk that the next computer does not have.
#[test]
fn a_link_is_followed() -> TestResult {
    let scratch = small_home()?;
    let home = scratch.home();
    let other = scratch.path().join("other-disk");
    write(&other.join("day-1"), "one")?;
    symlink(&other, home.join("days"))?;
    // One that leads back into the home, or to itself, does not lead round.
    symlink(&home, other.join("back"))?;
    symlink(&other, other.join("again"))?;
    symlink("circle", other.join("circle"))?;
    let (backup, key) = chosen(&scratch)?;
    let made = backup.make()?;
    let to = scratch.path().join("new");
    restore_to(&to, &file_of(&made), &key)?;
    assert_eq!(fs::read(to.join("days/day-1"))?, b"one");
    assert!(!fs::symlink_metadata(to.join("days"))?.is_symlink());
    for name in ["back", "again", "circle"] {
        assert!(!to.join("days").join(name).exists(), "{name}");
    }
    Ok(())
}

/// The history is on a disk that is not there. The copy is as good as it can
/// be, and nobody may take it for all of the home.
#[test]
fn what_leads_nowhere_is_named() -> TestResult {
    let scratch = small_home()?;
    let home = scratch.home();
    fs::remove_dir_all(home.join("history"))?;
    let disk = scratch.path().join("disk");
    symlink(&disk, home.join("history"))?;
    write(&home.join("rules/one"), "1")?;
    symlink("nowhere", home.join("rules/two"))?;
    symlink("circle", home.join("circle"))?;
    let (backup, key) = chosen(&scratch)?;
    let made = backup.make()?;
    assert_eq!(made.left_out, ["circle", "history", "rules/two"]);
    let said = made.warning().ok_or("no warning")?;
    assert!(said.contains("`history`"), "{said}");
    assert_eq!(
        check(&file_of(&made), &key, "1.4.0")?.left_out,
        made.left_out
    );
    assert_eq!(backup.status()?.last_good, Some(made));

    fs::remove_file(home.join("rules/two"))?;
    fs::remove_file(home.join("circle"))?;
    write(&disk.join("log-1"), "there")?;
    let made = backup.make()?;
    assert_eq!(made.left_out, [""; 0]);
    assert_eq!(made.warning(), None);
    Ok(())
}

/// A folder full of old links does not make a sentence that nobody reads, and a
/// name does nothing to the screen it is shown on.
#[test]
fn of_many_links_that_lead_nowhere_a_few_are_named() -> TestResult {
    let scratch = small_home()?;
    let old = scratch.home().join("old");
    fs::create_dir(&old)?;
    for number in 0..500 {
        symlink("nowhere", old.join(format!("{number:03}")))?;
    }
    symlink("nowhere", scratch.home().join("a\u{1b}[2J\nb"))?;
    let (backup, key) = chosen(&scratch)?;
    let made = backup.make()?;
    let checked = check(&file_of(&made), &key, "1.4.0")?;
    for said in [made.warning(), checked.warning()] {
        let said = said.ok_or("no warning")?;
        assert!(
            said.contains("`old/000`") && said.contains("498 more"),
            "{said}"
        );
        assert!(
            said.len() < 300 && !said.contains(char::is_control),
            "{said:?}"
        );
    }
    let status = fs::read(scratch.home().join("backup-status.json"))?;
    assert!(status.len() < 1_000);
    Ok(())
}

/// A copy has what the home itself can read, whoever makes it.
#[test]
fn a_copy_has_what_the_home_itself_can_read() -> TestResult {
    use std::os::unix::fs::chown;
    let scratch = small_home()?;
    // Nobody but root gets through here, as in /var/lib/private.
    let private = scratch.path().join("private");
    fs::create_dir(&private)?;
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700))?;
    let home = private.join("home");
    fs::rename(scratch.home(), &home)?;
    for name in [
        "",
        "history",
        "history/log-1",
        "names-and-rooms.json",
        "portal-sign-in.txt",
    ] {
        if chown(home.join(name), Some(4711), Some(4711)).is_err() {
            // Only root can be somebody else.
            return Ok(());
        }
    }
    let other = scratch.path().join("other");
    write(&other, "of somebody else")?;
    let backup = Backup::new(&home, crate::support::about());
    let key = backup.choose(&scratch.stick())?.key.ok_or("no key")?;
    check(&file_of(&backup.make()?), &key, "1.4.0")?;
    // By its owner, and by its group: that of root is not the one of the home,
    // although root often is in it a second time.
    #[cfg(target_os = "linux")]
    rustix::thread::set_thread_groups(&[rustix::process::Gid::ROOT])?;
    for mode in [0o600, 0o640] {
        fs::set_permissions(&other, fs::Permissions::from_mode(mode))?;
        symlink(&other, home.join("link"))?;
        let error = backup.make().err();
        assert!(
            matches!(error, Some(BackupError::Unreadable { .. })),
            "{error:?}"
        );
        fs::remove_file(home.join("link"))?;
    }
    // The program is root again.
    fs::set_permissions(&other, fs::Permissions::from_mode(0o600))?;
    assert_eq!(fs::read(&other)?, b"of somebody else");
    backup.make()?;
    Ok(())
}

/// The clock was three hours ahead once. The files from then are no other than
/// those of today.
#[test]
fn files_from_the_future_are_copied_like_all_others() -> TestResult {
    let scratch = small_home()?;
    let later = SystemTime::now() + Duration::from_secs(3 * 3_600);
    for number in 0..3 {
        let file = scratch.home().join(format!("history/detail-{number}"));
        write(&file, vec![number; 100_000])?;
        fs::File::options()
            .write(true)
            .open(&file)?
            .set_modified(later)?;
    }
    // They have been left alone for a moment.
    std::thread::sleep(Duration::from_millis(100));
    let (backup, _) = chosen(&scratch)?;
    let made = backup.make()?;
    // Each of them is in there once.
    assert!(made.bytes < 400_000, "{}", made.bytes);
    Ok(())
}

/// Somebody has a short way from the home to its copies.
#[test]
fn the_copies_are_not_in_the_copy() -> TestResult {
    let scratch = small_home()?;
    let home = scratch.home();
    symlink(scratch.stick(), home.join("copies"))?;
    // And one to the folder in which the sticks appear.
    let media = scratch.path().join("media");
    fs::create_dir(&media)?;
    write(&media.join("note"), "one")?;
    symlink(scratch.stick(), media.join("stick"))?;
    symlink(&media, home.join("media"))?;
    let (backup, key) = chosen(&scratch)?;
    backup.make()?;
    let made = backup.make()?;
    let contents = check(&file_of(&made), &key, "1.4.0")?;
    assert!(has(&contents, "media/note"));
    let names = contents
        .items
        .iter()
        .map(|item| item.path.display().to_string());
    let copies: Vec<_> = names.filter(|name| name.contains("age")).collect();
    assert_eq!(copies, [""; 0]);
    assert_eq!(made.left_out, [""; 0]);
    Ok(())
}

/// The parts of the home come and go, and nobody tells the copies of a new file.
#[test]
fn a_file_that_nobody_has_told_the_copies_of_is_in_them() -> TestResult {
    let scratch = small_home()?;
    let home = scratch.home();
    let names = [
        "zigbee-network.json",
        "something-new.of-next-year",
        ".hidden",
        "calendars-kept/a/b/c.ics",
        "no-ending",
        "energy.new",
        "helpers.json.damaged",
    ];
    for name in names {
        write(&home.join(name), name)?;
    }
    // This one is there only while the home runs.
    let _orders = UnixListener::bind(home.join("orders.sock"))?;
    let (backup, key) = chosen(&scratch)?;
    let made = backup.make()?;
    assert_eq!(made.left_out, [""; 0]);
    let to = scratch.path().join("new");
    restore_to(&to, &file_of(&made), &key)?;
    for name in names {
        assert_eq!(fs::read(to.join(name))?, name.as_bytes());
        let permissions = fs::metadata(to.join(name))?.permissions();
        assert_eq!(permissions.mode() & 0o777, 0o600, "{name}");
    }
    assert!(!to.join("orders.sock").exists());
    Ok(())
}

/// Not a copy with a hole in it that nobody knows of.
#[test]
fn a_file_that_cannot_be_read_is_named_and_there_is_no_copy() -> TestResult {
    let scratch = small_home()?;
    let home = scratch.home();
    write(&home.join("unreadable"), "secret")?;
    fs::set_permissions(home.join("unreadable"), fs::Permissions::from_mode(0o000))?;
    if fs::read(home.join("unreadable")).is_ok() {
        // The user root may read everything: there is nothing to see here.
        return Ok(());
    }
    let (backup, _) = chosen(&scratch)?;
    let error = backup.make().err();
    assert!(
        matches!(&error, Some(BackupError::Unreadable { path, .. }) if path.ends_with("unreadable")),
        "{error:?}"
    );
    assert_eq!(crate::support::copies(&scratch.stick())?.len(), 0);
    Ok(())
}
