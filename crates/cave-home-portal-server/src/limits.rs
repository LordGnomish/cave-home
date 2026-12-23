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

/// The bytes of a form. The largest one of the pages is a button with the
/// longest id a device can have, about 400; the rest is for whatever a person
/// pastes into the field for the name.
pub const LARGEST_FORM: usize = 4 * 1024;

/// How long a form may take after its head. It is in the same packet, or in
/// the next one.
pub const TIME_FOR_A_FORM: Duration = Duration::from_secs(10);

/// How long a device may take to be asked. Then the page says that it does not
/// respond.
///
/// The script of the page waits ten seconds for an answer
/// (cave-home-portal, `assets/portal.js`), and has to hear this one.
pub const TIME_FOR_A_DEVICE: Duration = Duration::from_secs(8);

/// Browsers that are signed in at once. One more ends the session that was
/// used least recently. That is room for a family of eight, each with eight
/// browsers.
pub const SESSIONS: usize = 64;

/// How long a session lasts without being used. It is as long as Home
/// Assistant keeps the sign-in of a browser that does not come back
/// (`REFRESH_TOKEN_EXPIRATION`, `homeassistant/auth/const.py`, release
/// 2026.5.2).
pub const LONGEST_ABSENCE: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// How long a browser keeps the cookie of a session: 400 days, which is as
/// long as it should keep any (draft-ietf-httpbis-rfc6265bis, section 5.5). It
/// is given the cookie anew long before that, and it is the hub that decides
/// when a session ends.
pub const LONGEST_COOKIE: Duration = Duration::from_secs(400 * 24 * 60 * 60);

/// How often a wrong name or password is looked at.
pub struct Pace {
    /// So many wrong tries make nobody wait.
    pub free: u32,
    /// The pause after the next one. Each further one is twice as long.
    pub first_pause: Duration,
    /// The longest pause.
    pub longest_pause: Duration,
}

/// The tries that come from one address. Five are for a person who has to
/// look twice. The pauses after that are shorter than typing it once more, up
/// to ten seconds, which is as long as somebody waits who shares the address.
pub const TRIES_OF_ONE_ADDRESS: Pace = Pace {
    free: 5,
    first_pause: Duration::from_secs(1),
    longest_pause: Duration::from_secs(10),
};

/// The tries of all addresses together: two a second, however many computers
/// take part. That is what makes the password long enough
/// ([`crate::sign_in`]). It is not slower because everybody who signs in then
/// waits for the others, half a second for each address that is trying too.
pub const TRIES_OF_ALL: Pace = Pace {
    free: 20,
    first_pause: Duration::from_millis(500),
    longest_pause: Duration::from_millis(500),
};

/// After this long without a wrong try the ones before are forgotten.
pub const WRONG_TRIES_COUNT_FOR: Duration = Duration::from_secs(15 * 60);

/// The addresses whose wrong tries are remembered. For one more the one is
/// forgotten that tried longest ago; the pace of all together stays.
pub const REMEMBERED_ADDRESSES: usize = 256;
