// SPDX-License-Identifier: Apache-2.0
//! How much of the home one program, one computer and all of them together can
//! have at its own port, and why.
//!
//! A program that hangs, one that sends without an end, one that does not read
//! what it has asked for: none of them may keep the others from the home, nor
//! the home from its stop. So whatever one of them can take has an end. What
//! `kubectl` and controllers do is far away from each of these numbers.
//!
//! A connection has one request (`connection`). So there is no time to wait
//! for a second one, and none that could stand behind the first.

use std::time::Duration;

/// Connections at once. One more waits in the queue of the listening socket
/// (listen(2)).
///
/// All of a home has 1024 files unless a person says otherwise (getrlimit(2),
/// systemd.exec(5), `LimitNOFILE=`), and its page and its devices need some,
/// too.
pub const CONNECTIONS: usize = 128;

/// Connections of one address at once, when other computers can reach the port.
/// One more is closed.
///
/// It is half of all, so that a computer that goes on connecting leaves the
/// other half to everybody else, and to the programs on this one.
pub const CONNECTIONS_OF_ONE_ADDRESS: usize = CONNECTIONS / 2;

/// Watches at once. One more is told to come again in [`TIME_TO_COME_AGAIN`].
///
/// A watch stays open for as long as its reader likes, so there has to be room
/// for the rest. A program that keeps an eye on all of the home has one watch
/// for each kind of object, and there can be two of them.
pub const WATCHES: usize = 32;

/// `kubectl` and the clients of Kubernetes try ten times
/// (`staging/src/k8s.io/client-go/rest/with_retry.go`, release 1.36).
pub const TIME_TO_COME_AGAIN: Duration = Duration::from_secs(1);

/// The bytes of the first line and the headers of a request. With more of them
/// the answer is `431 Request Header Fields Too Large`.
///
/// `kubectl` needs less than one KiB. The rest is for a long list of labels in
/// the address, and for the cookies of other programs on this computer, which
/// a browser sends along whatever the port is (RFC 6265, section 8.5).
pub const LARGEST_HEAD: usize = 16 * 1024;

/// How long the head of a request may take from the beginning of the
/// connection. Then the connection is closed. If it is encrypted, both sides
/// have as long to agree on that before.
pub const TIME_FOR_A_HEAD: Duration = Duration::from_secs(10);

/// The bytes of an object. With more of them the answer is `413 Content Too
/// Large`.
///
/// Kubernetes takes as many (`MaxRequestBodyBytes`,
/// `staging/src/k8s.io/apiserver/pkg/server/config.go`, release 1.36), so what
/// can be sent there can be sent here.
pub const LARGEST_BODY: usize = 3 * 1024 * 1024;

/// How long an object may take after its head. Then the answer is `408 Request
/// Timeout`.
///
/// The largest one is there in time from another computer with 1 Mbit/s.
pub const TIME_FOR_A_BODY: Duration = Duration::from_secs(30);

/// How long an answer, or an event of a watch, may take to leave the home. Then
/// the connection is closed.
///
/// That is time for a list of 3 MB at 1 Mbit/s. On this computer it takes a few
/// milliseconds.
pub const TIME_FOR_AN_ANSWER: Duration = Duration::from_secs(30);

/// How long the home waits for the other side to be done when it has answered
/// and closes the connection.
pub const TIME_TO_HEAR: Duration = Duration::from_secs(2);

/// How long another computer may be silent before the home asks whether it is
/// still there (tcp(7), `TCP_KEEPIDLE`). A laptop that was closed in the middle
/// of a watch does not say so, and its place is for somebody else.
pub const TIME_OF_SILENCE: Duration = Duration::from_secs(60);

/// How long answers that are on their way have when the home stops.
///
/// An answer is made in a few milliseconds, so this is for whoever is reading
/// one. Nobody else is waited for.
pub const TIME_TO_FINISH: Duration = Duration::from_secs(1);

/// What is said above about one number and another.
const _: () = {
    // Whoever watches as much as there can be watched can still ask for
    // something, also when other computers reach the port.
    assert!(WATCHES < CONNECTIONS_OF_ONE_ADDRESS);
};

#[cfg(test)]
mod tests {
    use super::{LARGEST_BODY, TIME_FOR_A_BODY, WATCHES};
    use cave_home_apiserver_rs::gvk::registered_resources;

    #[test]
    fn two_programs_can_watch_everything_there_is() {
        assert!(2 * registered_resources().len() <= WATCHES);
    }

    #[test]
    fn the_largest_object_is_there_in_time_at_a_megabit_a_second() {
        let seconds = LARGEST_BODY * 8 / 1_000_000;
        assert!(seconds < usize::try_from(TIME_FOR_A_BODY.as_secs()).unwrap_or(0));
    }
}
