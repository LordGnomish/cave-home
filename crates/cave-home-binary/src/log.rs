// SPDX-License-Identifier: Apache-2.0
//! The log of the home: the standard output of the program, a line for each
//! thing there is to say.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether the output of this process is the log ([`open`]).
static IS_OPEN: AtomicBool = AtomicBool::new(false);

/// Take the output of this process for the log of the home, as the program
/// does.
///
/// A process that runs homes for another reason leaves it out. Their lines are
/// printed then like everything else, so that those of a test stay with it.
pub fn open() {
    IS_OPEN.store(true, Ordering::Relaxed);
}

/// Write `line` to the log.
///
/// The home does not depend on it: when nobody reads the log any more, or
/// there is no room for it, the line is lost and the home goes on.
pub(crate) fn log_line(line: &str) {
    if IS_OPEN.load(Ordering::Relaxed) {
        let _ = writeln!(io::stdout(), "cave-home: {line}");
    } else {
        println!("cave-home: {line}");
    }
}
