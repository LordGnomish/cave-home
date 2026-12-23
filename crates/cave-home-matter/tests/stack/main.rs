// SPDX-License-Identifier: Apache-2.0
//! The parts of the protocol, each against values that others have published:
//! the examples of the Matter core specification and the test vectors of
//! connectedhomeip v1.3.0.0 (Apache-2.0). Every test names its source.

mod codes;

type TestError = Box<dyn std::error::Error>;
type TestResult<T = ()> = Result<T, TestError>;
