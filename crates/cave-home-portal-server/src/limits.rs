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
/// listening socket (listen(2)). Meanwhile every connection is closed with its
/// next answer, so that the one that waits has a place soon.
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

/// How long an answer, or an event, may take to leave the hub: the system has
/// to take all of it, and the browser has to acknowledge what the system has
/// sent (`crate::socket`). Then the connection is closed.
///
/// The page of a home with 200 lamps has 160 KB. At 7 KB a second, which is a
/// phone at the edge of its network, it is there after 23 seconds. The script
/// of the page waits for it as long as this (cave-home-portal,
/// `assets/portal.js`).
pub const TIME_FOR_AN_ANSWER: Duration = Duration::from_secs(30);

/// How long the hub waits for a browser to be done when the hub has answered
/// and closes the connection.
pub const TIME_TO_HEAR: Duration = Duration::from_secs(2);

/// How long requests that are being answered have when the Portal stops. It is
/// as long as device messaging waits for a device that does not read.
pub const TIME_TO_FINISH: Duration = Duration::from_secs(5);

/// The bytes of a form. That of a button has 350 with the longest id a device
/// can have. The answer to the question about doors has some 60 for each of
/// them, and so there is room for 250.
pub const LARGEST_FORM: usize = 16 * 1024;

/// How long a form may take after its head. It is in the same packet, or in
/// the next one.
pub const TIME_FOR_A_FORM: Duration = Duration::from_secs(10);

/// The messages that one address takes in a minute from a device that only sends
/// (`crate::deliveries`). A weather station sends one every few seconds at most.
pub const DELIVERIES_IN_A_MINUTE: u32 = 60;

/// The devices that send to one address. A household has one or two, and one that is
/// known keeps its place.
pub const DELIVERING_DEVICES: usize = 8;

/// How long a device is known that sends nothing: a little longer than the longest pause
/// of a weather station, which is ten minutes.
pub const KNOWN_DEVICE: Duration = Duration::from_secs(11 * 60);

/// How long a device may take to be asked. Then the page says that it does not
/// respond.
///
/// The script of the page waits ten seconds for an answer
/// (cave-home-portal, `assets/portal.js`), and has to hear this one.
pub const TIME_FOR_A_DEVICE: Duration = Duration::from_secs(8);

/// The same for a device with a motor, which may answer when it is there. A lock
/// of Nuki has half a minute for its bolt and gives up by itself five seconds
/// later (cave-home-lock). The script waits a little longer than this.
pub const TIME_FOR_A_MOTOR: Duration = Duration::from_secs(40);

/// Open pages of one session at once, each with its stream. One more takes the
/// place of the one that was opened first.
///
/// A browser opens six connections to one address and no more, and every open
/// page keeps one of them. With five there is always one left for a button.
pub const STREAMS_OF_A_SESSION: usize = 5;

/// Open pages of all together. One more takes the place of the one that was
/// opened first.
///
/// It is less than the connections of one address, so that the page can still
/// be loaded when everybody comes through the same proxy.
pub const STREAMS: usize = 48;

/// The devices that wait to be told to one page. With one more the page is
/// told to load itself again.
///
/// The events for so many lamps have 28 KB, as much as the page of a home with
/// 33 of them. In a larger home the page is larger than that, but it is loaded
/// once and has everything in it, however much more happens until then. Few
/// scenes have as many lamps.
pub const WAITING_DEVICES: usize = 32;

/// Browsers that are signed in at once. One more ends the session that was
/// used least recently. That is room for a family of eight, each with eight
/// browsers.
pub const SESSIONS: usize = 64;

/// How long a session lasts without being used. It is as long as Home
/// Assistant keeps the sign-in of a browser that does not come back
/// (`REFRESH_TOKEN_EXPIRATION`, `homeassistant/auth/const.py`).
pub const LONGEST_ABSENCE: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// How long a browser keeps the cookie of a session: 400 days, which is as
/// long as it should keep any (draft-ietf-httpbis-rfc6265bis, section 5.5). It
/// is given the cookie anew long before that, and it is the hub that decides
/// when a session ends.
pub const LONGEST_COOKIE: Duration = Duration::from_secs(400 * 24 * 60 * 60);

/// How often a wrong password is looked at.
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
/// to ten seconds. They add up for people who share an address, because its
/// tries are looked at one after the other.
pub const TRIES_OF_ONE_ADDRESS: Pace = Pace {
    free: 5,
    first_pause: Duration::from_secs(1),
    longest_pause: Duration::from_secs(10),
};

/// The tries of all addresses together: two a second, however many computers
/// take part. That is what makes the password long enough
/// ([`crate::sign_in::People`]). It is not slower because everybody who signs
/// in then waits for the others, half a second for each address that is trying
/// too.
pub const TRIES_OF_ALL: Pace = Pace {
    free: 20,
    first_pause: Duration::from_millis(500),
    longest_pause: Duration::from_millis(500),
};

/// The tries of one address that wait to be looked at. One more is told at once
/// to try again in a moment.
///
/// So a right password waits for forty seconds at most behind the wrong ones of
/// somebody who shares the address. A browser waits longer than that, and the
/// other connections of the address are free for those who are signed in.
pub const WAITING_TRIES_OF_ONE_ADDRESS: usize = 4;

/// The tries that wait altogether: a quarter of the connections. While half of
/// these places are taken an address has no second one, so that it takes many
/// addresses, and not only some, before somebody new has to try again later.
pub const WAITING_TRIES: usize = 32;

/// After this long without a wrong try the ones before are forgotten.
pub const WRONG_TRIES_COUNT_FOR: Duration = Duration::from_secs(15 * 60);

/// So many codes a lock takes one after the other before it has moved. Five are
/// for a person who has to look twice, as for a password.
pub const CODES_IN_A_ROW: u32 = TRIES_OF_ONE_ADDRESS.free;

/// After those it takes one in this time. Somebody who mistypes has a moment to
/// look the code up, and all codes of four digits take a week.
pub const PAUSE_BETWEEN_CODES: Duration = Duration::from_secs(60);

/// After this long without a code the ones before are forgotten.
pub const CODES_COUNT_FOR: Duration = WRONG_TRIES_COUNT_FOR;

/// The addresses whose wrong tries are remembered. For one more the one is
/// forgotten that tried longest ago; the pace of all together stays.
pub const REMEMBERED_ADDRESSES: usize = 256;

/// What is said above about one number and another.
const _: () = {
    /// The connections a browser opens to one address.
    const OF_A_BROWSER: usize = 6;
    assert!(STREAMS_OF_A_SESSION < OF_A_BROWSER);
    assert!(STREAMS < CONNECTIONS_OF_ONE_ADDRESS);
    // So whoever has a page open does not have to make room for a sign-in.
    assert!(STREAMS < SESSIONS);
    assert!(LONGEST_ABSENCE.as_secs() < LONGEST_COOKIE.as_secs());
    assert!(TRIES_OF_ONE_ADDRESS.free < TRIES_OF_ALL.free);
    assert!(WAITING_TRIES_OF_ONE_ADDRESS < WAITING_TRIES / 2);
    assert!(WAITING_TRIES == CONNECTIONS / 4);
    // To wait until the codes are forgotten is no faster than one a minute.
    let forgotten = CODES_COUNT_FOR.as_secs() / CODES_IN_A_ROW as u64;
    assert!(forgotten > PAUSE_BETWEEN_CODES.as_secs());
    assert!(10_000 * PAUSE_BETWEEN_CODES.as_secs() / (24 * 60 * 60) >= 6);
};

#[cfg(test)]
mod tests {
    use super::{TIME_FOR_A_DEVICE, TIME_FOR_A_MOTOR};
    use crate::testing::TestResult;
    use std::path::Path;
    use std::time::Duration;

    #[test]
    fn the_script_of_the_page_hears_that_a_device_does_not_respond() -> TestResult {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"));
        let path = path.join("../cave-home-portal/assets/portal.js");
        let script = std::fs::read_to_string(path)?;
        for (name, time) in [
            ("const inTime = ", TIME_FOR_A_DEVICE),
            ("const onTheWay = ", TIME_FOR_A_MOTOR),
        ] {
            let after = script.split_once(name);
            let waits = after.and_then(|(_, after)| after.split_once(';'));
            let (waits, _) = waits.ok_or("the script has another name for it")?;
            let waits = Duration::from_millis(waits.parse()?);
            assert!(time < waits, "{name}{waits:?}");
        }
        Ok(())
    }
}
