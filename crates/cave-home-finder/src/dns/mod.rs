// SPDX-License-Identifier: Apache-2.0
//! The messages of mDNS (RFC 6762, on RFC 1035) and what DNS-SD puts into
//! them (RFC 6763), as far as somebody needs them who asks and listens.

mod message;
mod name;
mod txt;

pub use message::{Data, Message, kind, questions, resolving};
#[cfg(test)]
pub use message::{Question, Record};
pub use name::Name;
pub use txt::Txt;

/// The largest message there can be (RFC 6762, 17), without the headers of IP
/// and UDP.
pub const LARGEST_MESSAGE: usize = 9000;

/// Why a message, or a part of it, cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Broken {
    #[error("it ends too early")]
    CutOff,
    #[error("it is larger than a message can be")]
    TooLarge,
    #[error("a name in it is not one")]
    Name,
    #[error("a record in it is not one")]
    Record,
}

#[cfg(test)]
mod tests;
