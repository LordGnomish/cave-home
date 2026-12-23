// SPDX-License-Identifier: Apache-2.0
//! A store that an earlier program wrote.
//!
//! The files in `tests/store-version-1` were written by the program that
//! brought version 1, the first there is, and are never written again: each
//! later version has to read them. They are the folder of a home in which
//! [`days`] happened.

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
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!("../../../tests/store-version-1/", $name)),
        )
    };
}

/// The files, by their names.
const FILES: [(&str, &[u8]); 17] = [
    file!("detail-20450-1-0000000058"),
    file!("detail-20451-1-0000000063"),
    file!("detail-20452-1-0000000069"),
    file!("detail-20453-1-0000000068"),
    file!("fiveminutes-20440-8-0000000072"),
    file!("fiveminutes-20448-1-0000000048"),
    file!("fiveminutes-20449-1-0000000054"),
    file!("fiveminutes-20450-1-0000000059"),
    file!("fiveminutes-20451-1-0000000064"),
    file!("fiveminutes-20452-1-0000000070"),
    file!("hours-20416-32-0000000073"),
    file!("hours-20448-1-0000000049"),
    file!("hours-20449-1-0000000055"),
    file!("hours-20450-1-0000000060"),
    file!("hours-20451-1-0000000065"),
    file!("hours-20452-1-0000000071"),
    file!("log-0000000066"),
];

#[test]
fn the_files_of_version_1_can_be_read() -> TestResult {
    let disk = TestDisk::default();
    for (name, content) in FILES {
        disk.put(name, content);
    }
    let kinds = ["log-", "detail-", "fiveminutes-", "hours-"];
    let is_there = |kind: &&str| FILES.iter().any(|(name, _)| name.starts_with(*kind));
    assert!(kinds.iter().all(|kind| is_there(kind)));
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
