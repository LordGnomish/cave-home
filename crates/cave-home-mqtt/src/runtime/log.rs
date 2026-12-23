// SPDX-License-Identifier: Apache-2.0
//! What the server writes to the log.
//!
//! The log is for whoever looks after the hub. What devices are told says who
//! is at home and when, and is not for it: a line says what has happened and
//! which client it is about, without a topic, a payload or a user name.

use std::fmt::{self, Display, Formatter};
use std::net::IpAddr;

tokio::task_local! {
    /// The address the connection comes from that a task serves.
    pub(super) static FROM: IpAddr;
}

/// As much of a client identifier as is written, in characters. A server has
/// to take identifiers of up to 23 (5.0 and 3.1.1 `[MQTT-3.1.3-5]`), and
/// devices rarely have longer ones.
const SHOWN: usize = 64;

/// The session of `client_id` has reached a limit on what waits in it
/// ([`Broker::take_full_sessions`](crate::broker::Broker::take_full_sessions)).
pub(super) fn session_is_full(client_id: &str) {
    tracing::warn!(
        client = %Client(client_id),
        "too many messages wait for this client, which is away or slow: older ones are dropped"
    );
}

/// A message of `client_id` was the first one not to be retained because there
/// is no room for more
/// ([`Broker::take_full_retained`](crate::broker::Broker::take_full_retained)).
pub(super) fn no_room_for_retained(client_id: &str) {
    tracing::warn!(
        client = %Client(client_id),
        "too many retained messages are kept: there was no room for one of this client, \
         and there is none for new topics until others are removed"
    );
}

/// A device was not let in. What it has said is in no line: a password with one
/// wrong letter is nearly the right one, and the user name may be the password
/// in the wrong field.
pub(super) fn not_let_in() {
    let address = FROM.try_with(|address| format!(" at {}", address.to_canonical()));
    tracing::warn!(
        "a device{} could not sign in to your home: its user name or its password is wrong",
        address.unwrap_or_default()
    );
}

/// A client identifier as it is written. It can be any text a client has
/// thought of, so it is escaped, which keeps it on its line, and cut off.
struct Client<'a>(&'a str);

impl Display for Client<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let mut characters = self.0.chars();
        for character in characters.by_ref().take(SHOWN) {
            write!(f, "{}", character.escape_debug())?;
        }
        if characters.next().is_some() {
            f.write_str("...")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Client, SHOWN};

    #[test]
    fn a_client_identifier_is_escaped_and_cut_off() {
        for (client_id, written) in [
            ("DVES_A1B2C3", "DVES_A1B2C3"),
            ("Wohnzimmer Süd", "Wohnzimmer Süd"),
            ("", ""),
            ("a\nb\\\u{0}\u{7f}\u{202e}", r"a\nb\\\0\u{7f}\u{202e}"),
        ] {
            assert_eq!(Client(client_id).to_string(), written);
        }
        // Characters are counted, not bytes.
        let exact = "ü".repeat(SHOWN);
        assert_eq!(Client(&exact).to_string(), exact);
        assert_eq!(Client(&format!("{exact}x")).to_string(), exact + "...");
    }
}
