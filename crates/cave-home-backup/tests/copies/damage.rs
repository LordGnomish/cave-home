// SPDX-License-Identifier: Apache-2.0
//! A copy that is not whole, or not for this program, or not for this key.

use crate::support::{
    Chance, TestResult, about, chosen, file_of, names, order, small_home, tree, write,
};
use cave_home_backup::{About, Backup, BackupError, RecoveryKey, check};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// Nothing is restored from `file`, and nothing is left of the attempt.
fn is_refused(scratch: &Path, file: &Path, key: &RecoveryKey) -> TestResult<BackupError> {
    let before = names(scratch)?;
    let to = scratch.join("new");
    let error = order(&to, file, key, false).run().err().ok_or("restored")?;
    assert_eq!(names(scratch)?, before);
    Ok(error)
}

/// The encryption is done in pieces of 65,536 bytes. A file that ends after a
/// whole one looks best.
#[test]
fn a_copy_that_was_cut_off_is_noticed() -> TestResult {
    let scratch = small_home()?;
    write(&scratch.home().join("large"), vec![1; 150_000])?;
    let (backup, key) = chosen(&scratch)?;
    let whole = fs::read(file_of(&backup.make()?))?;
    let file = scratch.path().join("cut");
    let mut chance = Chance::new(5);
    let begin = whole.len() % (65_536 + 16);
    let pieces = (0..whole.len() / (65_536 + 16)).map(|piece| begin + piece * (65_536 + 16));
    let anywhere = (0..40).map(|_| chance.below(whole.len() as u64));
    let anywhere: Vec<usize> = anywhere
        .map(|at| usize::try_from(at).unwrap_or(0))
        .collect();
    for len in pieces.chain(anywhere).chain([0, whole.len() - 1]) {
        fs::write(&file, &whole[..len])?;
        let error = is_refused(scratch.path(), &file, &key)?;
        assert!(
            matches!(
                error,
                BackupError::Damaged { .. } | BackupError::NotACopy { .. }
            ),
            "{len}: {error:?}"
        );
        assert!(check(&file, &key, "1.4.0").is_err(), "{len}");
    }
    Ok(())
}

#[test]
fn a_copy_that_was_changed_is_noticed() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let whole = fs::read(file_of(&backup.make()?))?;
    let file = scratch.path().join("changed");
    let mut chance = Chance::new(11);
    for _ in 0..100 {
        let mut changed = whole.clone();
        let at = usize::try_from(chance.below(whole.len() as u64))?;
        changed[at] ^= 1 << chance.below(8);
        fs::write(&file, &changed)?;
        is_refused(scratch.path(), &file, &key)?;
    }
    let mut longer = whole;
    longer.push(0);
    fs::write(&file, &longer)?;
    is_refused(scratch.path(), &file, &key)?;
    Ok(())
}

#[test]
fn another_key_does_not_open_a_copy() -> TestResult {
    let scratch = small_home()?;
    let (backup, _) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let error = is_refused(scratch.path(), &file, &RecoveryKey::make())?;
    assert!(matches!(error, BackupError::WrongKey), "{error:?}");
    Ok(())
}

#[test]
fn something_else_is_not_a_copy() -> TestResult {
    let scratch = small_home()?;
    let file = scratch.path().join("letter.txt");
    fs::write(&file, "Dear neighbours,\n")?;
    let error = is_refused(scratch.path(), &file, &RecoveryKey::make())?;
    assert!(matches!(error, BackupError::NotACopy { .. }), "{error:?}");
    let error = is_refused(
        scratch.path(),
        &scratch.path().join("none"),
        &RecoveryKey::make(),
    )?;
    assert!(error.to_string().contains("none"), "{error}");
    Ok(())
}

/// What a newer program writes may be something this one does not understand,
/// and a home that starts with it might lose it.
#[test]
fn a_copy_from_a_newer_program_is_refused_and_one_from_an_older_is_not() -> TestResult {
    for (program, is_fine) in [
        ("1.4.0", true),
        ("1.3.9", true),
        ("0.12.0", true),
        ("1.4.0-beta.1", true),
        ("1.4.1", false),
        ("1.10.0", false),
        ("2.0.0", false),
    ] {
        let scratch = small_home()?;
        let made_by = About {
            program: program.to_owned(),
            ..about()
        };
        let backup = Backup::new(scratch.home(), made_by);
        let key = backup.choose(&scratch.stick())?.key.ok_or("no key")?;
        let file = file_of(&backup.make()?);
        if is_fine {
            order(&scratch.path().join("new"), &file, &key, false).run()?;
            continue;
        }
        let error = is_refused(scratch.path(), &file, &key)?;
        assert!(matches!(error, BackupError::Newer { .. }), "{error:?}");
        let said = error.to_string();
        assert!(said.contains(program) && said.contains("1.4.0"), "{said}");
    }
    Ok(())
}

/// Not even the folders above the home are made, and what an earlier attempt has
/// left is as it was: the older program may be the wrong one for that too.
#[test]
fn a_copy_from_a_newer_program_is_refused_before_anything_is_touched() -> TestResult {
    let scratch = small_home()?;
    let made_by = About {
        program: "1.5.0".to_owned(),
        ..about()
    };
    let backup = Backup::new(scratch.home(), made_by);
    let key = backup.choose(&scratch.stick())?.key.ok_or("no key")?;
    let file = file_of(&backup.make()?);
    let left = scratch.path().join(".home.restoring");
    write(&left.join("home/names-and-rooms.json"), "half")?;
    fs::set_permissions(&left, fs::Permissions::from_mode(0o700))?;
    let before = tree(scratch.path())?;
    for to in [scratch.path().join("var/lib/new"), scratch.home()] {
        let error = order(&to, &file, &key, true).run().err();
        let error = error.ok_or("restored")?;
        assert!(matches!(error, BackupError::Newer { .. }), "{error:?}");
        assert!(tree(scratch.path())? == before, "{}", to.display());
        // What helps whoever wants to stay with the older program.
        let said = error.to_string();
        assert!(said.contains("before the update"), "{said}");
    }
    Ok(())
}

/// It is written on paper and typed in again, by whoever is there.
#[test]
fn a_key_can_be_typed_with_blanks_and_small_letters() -> TestResult {
    let scratch = small_home()?;
    let (backup, key) = chosen(&scratch)?;
    let file = file_of(&backup.make()?);
    let paper = key.to_write_down();
    for typed in [
        paper.to_lowercase(),
        paper.replace(' ', ""),
        format!("  {paper}\n"),
        key.for_the_age_tool(),
    ] {
        check(&file, &typed.parse()?, "1.4.0")?;
    }
    // One wrong letter is a typing mistake, and not another key.
    let mut wrong: Vec<char> = key.for_the_age_tool().chars().collect();
    let last = wrong.len() - 1;
    wrong[last] = if wrong[last] == 'Q' { 'P' } else { 'Q' };
    let wrong: String = wrong.into_iter().collect();
    let error = wrong.parse::<RecoveryKey>().err().ok_or("taken")?;
    assert!(matches!(error, BackupError::Mistyped), "{error:?}");
    assert!(!format!("{key:?}").contains(&key.for_the_age_tool()[20..30]));
    assert!(!error.to_string().contains(&wrong[20..30]));
    Ok(())
}
