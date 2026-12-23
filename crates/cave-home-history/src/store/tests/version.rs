// SPDX-License-Identifier: Apache-2.0
//! A store that an earlier program wrote.
//!
//! The files in `tests/store-version-1` were written by the program that
//! brought version 1, the first there is, and are never written again: each
//! later version has to read them. They are the folder of a home in which
//! [`days`] happened. Those in `tests/store-version-2` are of the same days,
//! by the program that brought version 2.

use super::disk::TestDisk;
use super::model::{Model, START, compare, happenings, open};
use super::support::{Dice, TestResult};
use crate::store::segment::{DAY, HOUR};
use crate::store::value::Change;

const DAYS: i64 = 14;

fn days() -> Vec<Change> {
    happenings(&mut Dice::new(2_026), START, START + DAYS * DAY)
}

macro_rules! file {
    ($version:literal, $name:literal) => {
        (
            $name,
            include_bytes!(concat!(
                "../../../tests/store-version-",
                $version,
                "/",
                $name
            )),
        )
    };
}

type File = (&'static str, &'static [u8]);

/// The files, by their names.
const FILES_1: [File; 17] = [
    file!("1", "detail-20450-1-0000000058"),
    file!("1", "detail-20451-1-0000000063"),
    file!("1", "detail-20452-1-0000000069"),
    file!("1", "detail-20453-1-0000000068"),
    file!("1", "fiveminutes-20440-8-0000000072"),
    file!("1", "fiveminutes-20448-1-0000000048"),
    file!("1", "fiveminutes-20449-1-0000000054"),
    file!("1", "fiveminutes-20450-1-0000000059"),
    file!("1", "fiveminutes-20451-1-0000000064"),
    file!("1", "fiveminutes-20452-1-0000000070"),
    file!("1", "hours-20416-32-0000000073"),
    file!("1", "hours-20448-1-0000000049"),
    file!("1", "hours-20449-1-0000000055"),
    file!("1", "hours-20450-1-0000000060"),
    file!("1", "hours-20451-1-0000000065"),
    file!("1", "hours-20452-1-0000000071"),
    file!("1", "log-0000000066"),
];

const FILES_2: [File; 17] = [
    file!("2", "detail-20450-1-0000000058"),
    file!("2", "detail-20451-1-0000000063"),
    file!("2", "detail-20452-1-0000000069"),
    file!("2", "detail-20453-1-0000000068"),
    file!("2", "fiveminutes-20440-8-0000000072"),
    file!("2", "fiveminutes-20448-1-0000000048"),
    file!("2", "fiveminutes-20449-1-0000000054"),
    file!("2", "fiveminutes-20450-1-0000000059"),
    file!("2", "fiveminutes-20451-1-0000000064"),
    file!("2", "fiveminutes-20452-1-0000000070"),
    file!("2", "hours-20416-32-0000000073"),
    file!("2", "hours-20448-1-0000000049"),
    file!("2", "hours-20449-1-0000000055"),
    file!("2", "hours-20450-1-0000000060"),
    file!("2", "hours-20451-1-0000000065"),
    file!("2", "hours-20452-1-0000000071"),
    file!("2", "log-0000000066"),
];

#[test]
fn the_files_of_version_1_can_be_read() -> TestResult {
    can_be_read(&FILES_1, 1)
}

#[test]
fn the_files_of_version_2_can_be_read() -> TestResult {
    can_be_read(&FILES_2, 2)
}

fn can_be_read(files: &[File], version: u8) -> TestResult {
    let disk = TestDisk::default();
    for (name, content) in files {
        assert_eq!(content[4], version, "{name}");
        disk.put(name, content);
    }
    let kinds = ["log-", "detail-", "fiveminutes-", "hours-"];
    let is_there = |kind: &&str| files.iter().any(|(name, _)| name.starts_with(*kind));
    assert!(kinds.iter().all(is_there));
    let mut model = Model::default();
    for change in days() {
        model.add(&change);
    }
    let history = open(&disk)?;
    let now = START + DAYS * DAY;
    compare(&history, &model, now)?;
    // And it goes on from there.
    for day in 1..12 {
        history.tidy(now + day * DAY + HOUR, true)?;
    }
    compare(&history, &model, now + 11 * DAY)
}
