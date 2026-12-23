// SPDX-License-Identifier: Apache-2.0
//! The program ends in the middle, a hundred times, at a moment nobody chose.
//!
//! The program is this test program once more, with one test of its own and
//! what it has to do in its environment.

use crate::support::{
    Chance, PROGRAM, Scratch, TestResult, about, chosen, copies, file_of, home_tree, names, order,
    rounds, small_home, tree, write,
};
use cave_home_backup::{Backup, RecoveryKey, check};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fs};

const WHAT: &str = "CAVE_HOME_BACKUP_TEST_DOES";
const FOLDER: &str = "CAVE_HOME_BACKUP_TEST_FOLDER";

/// What the second program does. Without its environment this is no test.
#[test]
fn the_program_that_is_killed() -> TestResult {
    let (Ok(what), Some(folder)) = (env::var(WHAT), env::var_os(FOLDER)) else {
        return Ok(());
    };
    let folder = PathBuf::from(folder);
    if what == "make" {
        Backup::new(folder.join("home"), about()).make()?;
        return Ok(());
    }
    let key: RecoveryKey = fs::read_to_string(folder.join("key"))?.parse()?;
    let file = folder.join("copy.age");
    order(&folder.join("to"), &file, &key, what == "replace").run()?;
    Ok(())
}

fn program(what: &str, scratch: &Scratch) -> TestResult<Command> {
    let mut command = Command::new(env::current_exe()?);
    command
        .args(["--exact", "killed::the_program_that_is_killed"])
        .env(WHAT, what)
        .env(FOLDER, scratch.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(command)
}

/// How long the program takes when nobody ends it.
fn whole(what: &str, scratch: &Scratch) -> TestResult<Duration> {
    let begun = Instant::now();
    assert!(program(what, scratch)?.status()?.success());
    Ok(begun.elapsed())
}

/// Start the program and end it at some moment up to a little after `whole`.
fn kill(what: &str, scratch: &Scratch, whole: Duration, chance: &mut Chance) -> TestResult {
    let mut running = program(what, scratch)?.spawn()?;
    let most = u64::try_from(whole.as_micros())? * 11 / 10;
    thread::sleep(Duration::from_micros(chance.below(most.max(1))));
    running.kill()?;
    running.wait()?;
    Ok(())
}

fn home_to_kill() -> TestResult<Scratch> {
    let scratch = small_home()?;
    for number in 0_u8..20 {
        let name = format!("rules/{number}");
        write(&scratch.home().join(name), vec![number; 2_000])?;
    }
    Ok(scratch)
}

#[test]
fn a_copy_that_is_killed_leaves_the_good_ones() -> TestResult {
    let scratch = home_to_kill()?;
    let (backup, key) = chosen(&scratch)?;
    let first = backup.make()?;
    let whole = whole("make", &scratch)?;
    let mut chance = Chance::new(17);
    let mut looked_at = BTreeSet::new();
    for round in 0..rounds(100) {
        kill("make", &scratch, whole, &mut chance)?;
        let there = copies(&scratch.stick())?;
        assert!(there.contains(&first.name), "{round}: {there:?}");
        for name in there {
            if looked_at.insert(name.clone()) {
                check(&scratch.stick().join(name), &key, PROGRAM)?;
            }
        }
        assert!(backup.status()?.last_good.is_some(), "{round}");
    }
    // Nothing of all that is left after the next one.
    backup.make()?;
    let left = names(&scratch.stick())?;
    assert_eq!(left.len(), copies(&scratch.stick())?.len() + 1, "{left:?}");
    let left = names(&scratch.home())?;
    assert!(
        !left.iter().any(|name| name.contains("scratch")),
        "{left:?}"
    );
    Ok(())
}

/// Put a copy and its key where the program finds them.
fn with_copy(scratch: &Scratch) -> TestResult<RecoveryKey> {
    let (backup, key) = chosen(scratch)?;
    fs::copy(file_of(&backup.make()?), scratch.path().join("copy.age"))?;
    fs::write(scratch.path().join("key"), key.for_the_age_tool())?;
    Ok(key)
}

#[test]
fn a_restore_that_is_killed_leaves_nothing_or_all() -> TestResult {
    let scratch = home_to_kill()?;
    let key = with_copy(&scratch)?;
    let wanted = home_tree(&scratch.home())?;
    let to = scratch.path().join("to");
    let whole = whole("restore", &scratch)?;
    fs::remove_dir_all(&to)?;
    let mut chance = Chance::new(23);
    let mut all = 0;
    for round in 0..rounds(100) {
        kill("restore", &scratch, whole, &mut chance)?;
        if to.exists() {
            assert_eq!(tree(&to)?, wanted, "{round}");
            fs::remove_dir_all(&to)?;
            all += 1;
        }
    }
    assert!(all < rounds(100), "nothing was ever interrupted");
    order(&to, &scratch.path().join("copy.age"), &key, false).run()?;
    assert_eq!(tree(&to)?, wanted);
    let left = names(scratch.path())?;
    assert_eq!(left, ["copy.age", "home", "key", "stick", "to"]);
    Ok(())
}

/// The home from before is there in full as well, in its place or aside.
#[test]
fn a_home_that_is_being_replaced_is_never_lost() -> TestResult {
    let scratch = home_to_kill()?;
    let key = with_copy(&scratch)?;
    let new = home_tree(&scratch.home())?;
    let to = scratch.path().join("to");
    write(&to.join("names-and-rooms.json"), "before")?;
    write(&to.join("history/log-9"), vec![9; 50_000])?;
    let old = tree(&to)?;
    let whole = whole("replace", &scratch)?;
    let mut chance = Chance::new(29);
    let homes = || -> TestResult<usize> {
        // Of the old home there is one, wherever it is by now.
        let mut found = 0;
        for name in names(scratch.path())? {
            let path = scratch.path().join(&name);
            for path in [path.join("home"), path] {
                if path.is_dir() && home_tree(&path)? == old {
                    found += 1;
                }
            }
        }
        Ok(found)
    };
    for round in 0..rounds(100) {
        kill("replace", &scratch, whole, &mut chance)?;
        let there = home_tree(&to)?;
        assert!(there == old || there == new, "{round}");
        assert_eq!(homes()?, 1, "{round}: {:?}", names(scratch.path())?);
    }
    let restored = order(&to, &scratch.path().join("copy.age"), &key, true).run()?;
    assert_eq!(home_tree(&to)?, new);
    assert!(restored.kept_aside.is_some());
    assert_eq!(homes()?, 1);
    let left = names(scratch.path())?;
    assert!(
        !left.iter().any(|name| name.contains("restoring")),
        "{left:?}"
    );
    Ok(())
}
