// SPDX-License-Identifier: Apache-2.0
//! How often somebody may try, and how long somebody waits.
//!
//! What decides about that stands here, apart from what talks with people and
//! devices (ADR-050). The clock, the mutex and the words for people stay with
//! whoever uses it.
//!
//! - [`code`] — the code of a household, and how often somebody may be wrong
//!   about it.
//! - [`in_a_row`] — how many codes a lock takes that does not say whether one was
//!   wrong.
//! - [`keypad`] — a keypad that takes no code for a while after too many wrong
//!   ones.
//! - [`pauses`] — pauses that get longer.
//!
//! The first sentence of each function is what it promises, and it is to be
//! proved one day. Until then `tests/promises` goes through all cases, or through
//! many where they cannot be counted. So that nothing else can have a say in it,
//! there is no library here, and what the standard library has of clocks, files,
//! mutexes and hash maps is out of reach as well: `no_std`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod code;
pub mod in_a_row;
pub mod keypad;
pub mod pauses;

pub use code::{CodeCredential, CodeDigest, CodeError, CodeVerdict, LockCode};
pub use in_a_row::{CodesInARow, LockRule};
pub use keypad::{Checked, Keypad};
pub use pauses::Backoff;
