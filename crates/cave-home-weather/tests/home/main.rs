// SPDX-License-Identifier: Apache-2.0
//! The weather in a running home, with a clock that the test turns, rules from a
//! text, and a web server of our own. Nobody here asks the real service.

mod internet;
mod rules;
mod states;
mod support;
mod warnings;
