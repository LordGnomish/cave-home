// SPDX-License-Identifier: Apache-2.0
//! What of the data folder is in a copy.

use crate::support::{TestResult, chosen, file_of, home_tree, restore_to, small_home, tree, write};
use cave_home_backup::{BackupError, Contents, check};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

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
