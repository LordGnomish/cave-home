// SPDX-License-Identifier: Apache-2.0
//! How much of the hub one browser, one address and all of them together can
//! have, and why.
//!
//! A hub is a small computer, and everything in the network of the home can
//! connect to it. A phone that leaves the house in the middle of a page, a
//! program that hangs or one that asks without a pause: none of them may take
//! the page away from the others. So whatever a browser can take has an end.
//! A household is far away from each of these numbers.

use std::time::Duration;

/// Connections at once. A browser has six to one address at most, so there is
/// room for twenty that use all of them. One more waits in the queue of the
/// listening socket (listen(2)) until another one is closed.
pub const CONNECTIONS: usize = 128;

/// Connections of one address at once. One more is closed.
///
/// It is half of all, so that a device that goes on connecting leaves the
/// other half to everybody else. It is not less, because all who come through
/// a proxy or a second router have one address.
pub const CONNECTIONS_OF_ONE_ADDRESS: usize = CONNECTIONS / 2;

/// The bytes of the first line and the headers of a request. With more of them
/// the answer is `431 Request Header Fields Too Large`.
///
/// A browser needs less than one KiB. The rest is for cookies: a browser
/// sends along those of every other program on the same computer, whatever
/// its port (RFC 6265, section 8.5).
pub const LARGEST_HEAD: usize = 16 * 1024;

/// How long the whole head of a request may take, from the beginning of the
/// connection or the end of the last answer. Then the connection is closed,
/// whether a part of a head has arrived or nothing.
///
/// A browser sends it in one go. What this ends in a home are connections that
/// a browser keeps for its next request; it opens another one then, which
/// takes a few milliseconds.
pub const TIME_FOR_A_HEAD: Duration = Duration::from_secs(10);

/// How long an answer, or an event, may take to leave the hub. Then the
/// connection is closed.
///
/// The page of a home with 200 devices is about 150 KB. At 5 KB a second,
/// which is a phone at the edge of its network, it is there in time.
pub const TIME_FOR_AN_ANSWER: Duration = Duration::from_secs(30);

/// How long the hub waits for a browser that is still sending when the hub has
/// answered and is done with the connection.
pub const TIME_TO_HEAR: Duration = Duration::from_secs(2);

/// How long requests that are being answered have when the Portal stops. It is
/// as long as device messaging waits for a device that does not read.
pub const TIME_TO_FINISH: Duration = Duration::from_secs(5);
