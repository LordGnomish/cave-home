// SPDX-License-Identifier: Apache-2.0
//! The home's own port (127.0.0.1:6443 unless a person says otherwise): who
//! gets an answer there, and what an answer to somebody else is.
//!
//! The home is the real one, in the process of the test, on a free port of
//! 127.0.0.1. Everybody talks to it over real sockets, in the bytes the test
//! writes down ([`client`]).

mod client;
mod http;
mod support;
