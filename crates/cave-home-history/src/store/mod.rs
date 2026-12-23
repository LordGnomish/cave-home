// SPDX-License-Identifier: Apache-2.0
//! The store on disk.

mod bits;
mod coding;
mod disk;
mod log;
mod segment;
mod value;
mod window;

#[cfg(test)]
mod tests;

pub use value::{Change, Description, Entry, Number, Value};
