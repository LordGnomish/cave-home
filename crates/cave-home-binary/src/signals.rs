// SPDX-License-Identifier: Apache-2.0
//! What tells the home of this process to stop.

use std::future::pending;
use std::io;
use tokio::signal::unix::{Signal, SignalKind, signal};

/// The signals that stop a home, and none of them ends the program by itself
/// any more.
pub struct Signals {
    /// Ctrl-C.
    interrupt: Signal,
    /// From an init system or `kill`, as in K3s.
    terminate: Signal,
    /// The window of the terminal is closed. A person sends the same to a
    /// service that is to read its settings again, and the unit of cave-home
    /// starts it anew after the stop. `None` if whoever has started the home
    /// wants it to go on without them.
    hang_up: Option<Signal>,
}

impl Signals {
    /// Those of this process, from now on.
    ///
    /// # Errors
    /// The system does not let the program wait for one of them.
    pub fn new() -> io::Result<Self> {
        let hang_up = SignalKind::hangup();
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
            hang_up: if is_ignored(hang_up) {
                None
            } else {
                Some(signal(hang_up)?)
            },
        })
    }

    /// Wait for the first of them.
    pub async fn first(self) {
        let Self {
            mut interrupt,
            mut terminate,
            hang_up,
        } = self;
        let hung_up = async {
            match hang_up {
                Some(mut signal) => signal.recv().await,
                None => pending().await,
            }
        };
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
            _ = hung_up => {}
        }
    }
}

/// Whether this process ignores `signal`. It has that from whoever has started
/// it: a program that `nohup` starts does not mind that its terminal is gone.
/// Where the system does not say so, it does mind.
fn is_ignored(signal: SignalKind) -> bool {
    let status = std::fs::read_to_string("/proc/self/status");
    status.is_ok_and(|status| ignores(&status, signal))
}

/// Whether a process with this `status` ignores `signal`. In it is a mask in
/// hexadecimal digits whose lowest bit is for signal 1
/// (`SigIgn`, `proc_pid_status(5)`).
fn ignores(status: &str, signal: SignalKind) -> bool {
    let mask = status.lines().find_map(|line| line.strip_prefix("SigIgn:"));
    let mask = mask.and_then(|mask| u128::from_str_radix(mask.trim(), 16).ok());
    mask.is_some_and(|mask| (mask >> (signal.as_raw_value() - 1)) & 1 == 1)
}

#[cfg(test)]
mod tests {
    use super::{SignalKind, ignores};

    #[test]
    fn a_signal_is_ignored_if_its_bit_is_set() {
        let status =
            |mask: &str| format!("Name:\tx\nSigBlk:\t0001\nSigIgn:\t{mask}\nSigCgt:\t0001\n");
        let (hang_up, pipe) = (SignalKind::hangup(), SignalKind::pipe());
        for (mask, both) in [
            ("0000000000000000", [false, false]),
            ("0000000000000001", [true, false]),
            // As systemd starts a program.
            ("0000000000001000", [false, true]),
            ("0000000000001007", [true, true]),
            // As on a system with 128 signals.
            ("80000000000000000000000000000001", [true, false]),
            ("none", [false, false]),
        ] {
            let status = status(mask);
            assert_eq!(
                [hang_up, pipe].map(|one| ignores(&status, one)),
                both,
                "{mask}"
            );
        }
        assert!(!ignores("", hang_up));
    }
}
