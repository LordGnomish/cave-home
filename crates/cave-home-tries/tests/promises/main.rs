// SPDX-License-Identifier: Apache-2.0
//! What the functions of this crate promise.
//!
//! It is the first sentence of each of them. Where all cases can be counted the
//! tests go through all of them, and elsewhere through many that are drawn, the
//! same in every run. They see only what everybody can use, so they stay as they
//! are when the inside is made in another way.

mod codes;
mod drawn;
mod in_a_row;
mod keypad;
mod pauses;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What decides needs nothing else, and so nothing else can change it.
#[test]
fn the_crate_has_no_library() {
    let tables = include_str!("../../Cargo.toml").lines();
    let mut libraries =
        tables.filter(|line| line.starts_with('[') && line.contains("dependencies"));
    assert_eq!(libraries.next(), None);
}
