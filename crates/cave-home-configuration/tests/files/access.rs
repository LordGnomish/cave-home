// SPDX-License-Identifier: Apache-2.0
//! Which files were read, and who else on the computer can read or change
//! them.

use crate::support::{Folder, TestResult};
use cave_home_configuration::HomeFile;
use std::fs::{Permissions, set_permissions};
use std::os::unix::fs::PermissionsExt;

#[test]
fn every_file_that_was_read_is_listed_once() -> TestResult {
    let folder = Folder::with(&[
        (
            "configuration.yaml",
            "a: [!include x.yaml, !include x.yaml]\nb: !include_dir_list more\nc: !secret d\n",
        ),
        ("x.yaml", "1"),
        ("more/y.yaml", "2"),
        ("secrets.yaml", "d: 3"),
        ("other.yaml", "4"),
    ])?;
    let home = folder.read()?;
    let names: Vec<&str> = home.files.iter().map(|file| &*file.name).collect();
    assert_eq!(
        names,
        [
            "configuration.yaml",
            "x.yaml",
            "more/y.yaml",
            "secrets.yaml"
        ]
    );
    assert_eq!(home.files[2].path, folder.path().join("more/y.yaml"));
    Ok(())
}

/// Whoever cannot enter the folder does not reach the file, whatever its own
/// permissions say. Whoever can put files into the folder can put another one
/// in its place.
#[test]
fn others_can_read_or_change_what_file_and_folder_allow() -> TestResult {
    let folder = Folder::with(&[("configuration.yaml", "a: 1\n")])?;
    let file = folder.path().join("configuration.yaml");
    for (of_the_folder, of_the_file, can_read, can_change) in [
        (0o755, 0o644, true, false),
        (0o755, 0o600, false, false),
        (0o755, 0o640, true, false),
        (0o755, 0o666, true, true),
        (0o755, 0o620, false, true),
        (0o755, 0o602, false, true),
        (0o700, 0o666, false, false),
        // The group gets in and may not, everybody else may and does not.
        (0o750, 0o606, false, false),
        (0o750, 0o660, true, true),
        (0o705, 0o660, false, false),
        (0o775, 0o600, false, true),
        (0o703, 0o600, false, true),
        // Without the right to enter it, that to write in it is worth nothing.
        (0o720, 0o600, false, false),
        // As in the folder for temporary files: only the owner may replace.
        (0o1777, 0o600, false, false),
    ] {
        set_permissions(&file, Permissions::from_mode(of_the_file))?;
        set_permissions(folder.path(), Permissions::from_mode(of_the_folder))?;
        let home = folder.read()?;
        let found = (
            home.files[0].others_can_read,
            home.files[0].others_can_change,
        );
        let case = format!("{of_the_folder:o} {of_the_file:o}");
        assert_eq!(found, (can_read, can_change), "{case}");
    }
    set_permissions(folder.path(), Permissions::from_mode(0o700))?;
    Ok(())
}

/// A file that somebody else reads can be looked at in the same way.
#[test]
fn one_file_can_be_looked_at_alone() -> TestResult {
    let folder = Folder::with(&[("automations.yaml", "[]")])?;
    let path = folder.path().join("automations.yaml");
    set_permissions(folder.path(), Permissions::from_mode(0o755))?;
    for (mode, expected) in [(0o600, (false, false)), (0o646, (true, true))] {
        set_permissions(&path, Permissions::from_mode(mode))?;
        let found = HomeFile::look("automations.yaml", &path)?;
        assert_eq!((found.others_can_read, found.others_can_change), expected);
        assert_eq!((&*found.name, &found.path), ("automations.yaml", &path));
    }
    assert!(HomeFile::look("x", &folder.path().join("x")).is_err());
    Ok(())
}
