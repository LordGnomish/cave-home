// SPDX-License-Identifier: Apache-2.0
//! A small file that is there again after a restart.

use cave_home_energy::Kept;
use cave_home_energy::testing::{Log, Scratch, TestResult};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;

type Counted = BTreeMap<String, u32>;

fn counted(count: u32) -> Counted {
    // Longer than what fits into one page of the disk.
    let names = (0..500).map(|name| (format!("sensor.number_{name}"), count));
    names.collect()
}

#[test]
fn what_was_saved_is_there_again() -> TestResult {
    let log = Log::listen();
    let scratch = Scratch::new()?;
    let path = scratch.path().join("counted.json");
    let mut kept = Kept::new(Some(path.clone()));
    assert_eq!(kept.load::<Counted>(), Counted::new());
    kept.save(&counted(1));
    kept.save(&counted(2));
    assert_eq!(kept.load::<Counted>(), counted(2));
    let again: Counted = Kept::new(Some(path.clone())).load();
    assert_eq!(again, counted(2));
    // Nobody else on the hub has to know when the family is at home.
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(std::fs::read_dir(scratch.path())?.count(), 1);
    // Without a file it is forgotten.
    let mut forgetful = Kept::new(None);
    forgetful.save(&counted(3));
    assert_eq!(forgetful.load::<Counted>(), Counted::new());
    assert_eq!(log.lines(), [""; 0]);
    Ok(())
}

#[test]
fn a_file_that_cannot_be_read_or_written_is_told_once() -> TestResult {
    let log = Log::listen();
    let scratch = Scratch::new()?;
    let folder = scratch.path().join("later");
    let path = folder.join("counted.json");
    let mut kept = Kept::new(Some(path.clone()));
    for count in 0..3 {
        kept.save(&counted(count));
    }
    let lines = log.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("cannot be saved"), "{lines:?}");
    std::fs::create_dir(&folder)?;
    kept.save(&counted(4));
    assert_eq!(kept.load::<Counted>(), counted(4));
    // It begins once more.
    std::fs::remove_dir_all(&folder)?;
    kept.save(&counted(5));
    assert_eq!(log.lines().len(), 2);

    std::fs::create_dir(&folder)?;
    std::fs::write(&path, "[1, 2")?;
    assert_eq!(kept.load::<Counted>(), Counted::new());
    let lines = log.lines();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[2].contains("cannot be read"), "{lines:?}");
    Ok(())
}
