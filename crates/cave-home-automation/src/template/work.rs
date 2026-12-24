// SPDX-License-Identifier: Apache-2.0
//! How much a template can do.
//!
//! Everybody in the home waits for the answer of a template. The engine counts
//! the steps of one, but a filter that goes through a long list is a single
//! step for it. So what is in the lists counts here. Home Assistant has no such
//! limit.

use std::cell::Cell;

use minijinja::Error;
use minijinja::value::{Value, ValueKind};

use super::python::error;

/// The steps of one template: a loop over ten thousand things with a hundred
/// steps for each.
pub const STEPS: u64 = 1_000_000;
/// How many things its filters and its looks at the states can go through.
const THINGS: usize = 2_000_000;

thread_local! {
    /// `None` once it was too much, until the next template begins.
    static LEFT: Cell<Option<usize>> = const { Cell::new(Some(THINGS)) };
}

/// The next template begins on this thread.
pub fn begin() {
    LEFT.set(Some(THINGS));
}

/// The template goes through so many things.
pub fn goes_through(things: usize) -> Result<(), Error> {
    let left = LEFT.get().and_then(|left| left.checked_sub(things));
    LEFT.set(left);
    left.map(|_| ())
        .ok_or_else(|| error("the template has too much to do"))
}

/// The same for what is in `list`, if it is one.
pub fn goes_through_all(list: &Value) -> Result<(), Error> {
    if !matches!(
        list.kind(),
        ValueKind::Seq | ValueKind::Map | ValueKind::Iterable
    ) {
        return Ok(());
    }
    let hint = || list.try_iter().map_or(0, |all| all.size_hint().0);
    goes_through(list.len().unwrap_or_else(hint))
}
