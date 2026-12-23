// SPDX-License-Identifier: Apache-2.0
//! The parts of the protocol, each against values that others have published:
//! the examples of the Matter core specification and the test vectors of
//! connectedhomeip v1.3.0.0 (Apache-2.0). Every test names its source.

mod attestation;
mod case;
mod certificates;
mod codes;
mod crypto;
#[path = "../common/factory.rs"]
mod factory;
mod im;
mod link;
mod messages;
mod pase;
mod spake2p;
mod tlv;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult<T = ()> = Result<T, TestError>;

/// The bytes that `text` writes down, with spaces between them or not.
fn hex(text: &str) -> TestResult<Vec<u8>> {
    let text: String = text.split_whitespace().collect();
    Ok(hex::decode(text)?)
}

/// The bytes called `name` in `file`, one of those in `tests/vectors`.
fn vector(file: &str, name: &str) -> TestResult<Vec<u8>> {
    let line = file.lines().find_map(|line| {
        let (first, bytes) = line.split_once(' ')?;
        (first == name).then_some(bytes)
    });
    hex(line.ok_or_else(|| format!("there is no `{name}`"))?)
}
