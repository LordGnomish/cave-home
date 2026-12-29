// SPDX-License-Identifier: Apache-2.0
//! What the server writes to the log.
//!
//! The log is for whoever looks after the hub. What devices are told says who
//! is at home and when, and is not for it: a line says what has happened and
//! which client it is about, without a topic, a payload or a user name.

use crate::storage::Found;
use std::fmt::{self, Display, Formatter};
use std::io;
use std::net::IpAddr;
use tokio_rustls::rustls::{Error, InvalidMessage};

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

/// There are as many connections as the server takes.
pub(super) fn too_many_connections(limit: usize) {
    tracing::warn!(
        limit,
        "as many devices are connected as your home takes: others are turned away until some leave"
    );
}

/// There are as many connections from `address` as the server takes.
pub(super) fn too_many_from(address: IpAddr, limit: usize) {
    tracing::warn!(
        %address,
        limit,
        "as many devices are connected from one address as your home takes: others from there \
         are turned away until some leave"
    );
}

/// A device came without encryption that has to have it.
pub(super) fn has_to_be_encrypted(address: IpAddr) {
    tracing::warn!(
        "a device at {address} came without encryption and was not let in: have it come to the \
         encrypted port, or write its address after `unencrypted` in configuration.yaml"
    );
}

/// A device and the server have not agreed on an encryption. The `error` says whose
/// fault that was: a device that does not know the certificate says so with an alert,
/// and what one sends that does not encrypt at all is no message of TLS.
pub(super) fn no_encryption_agreed_on(address: IpAddr, error: &io::Error) {
    let trouble = error.get_ref().and_then(|error| error.downcast_ref());
    let is_plain = matches!(
        trouble,
        Some(Error::InvalidMessage(InvalidMessage::InvalidContentType))
    );
    if is_plain {
        tracing::warn!(
            "a device at {address} came to the encrypted port and does not encrypt: switch that on \
             in the device, or give it the port for the others, which is 1883 unless you have \
             chosen another one"
        );
        return;
    }
    tracing::warn!(
        "a device at {address} wanted to come encrypted and did not get in ({error}) — if it does \
         not know the certificate of your home, tell it, as docs/devices/https.md says"
    );
}

/// What there was on disk when the server was started. Nothing is said when that
/// is what one expects.
pub(super) fn found(file: &str, found: &Found) {
    match found {
        Found::Nothing | Found::Whole => {}
        Found::CutOff => tracing::warn!(
            file,
            "the end of what was saved is damaged, most likely because the power failed: \
             what your devices have said in the last minutes before that may be missing"
        ),
        Found::Damaged {
            kept_as: Some(kept_as),
        } => tracing::warn!(
            file,
            kept_as,
            "a part of what was saved is damaged: what your devices have said after that is \
             missing until they say it again, and the old file has been kept"
        ),
        Found::Damaged { kept_as: None } => tracing::warn!(
            file,
            "a part of what was saved is damaged: what your devices have said after that is \
             missing until they say it again"
        ),
        Found::Unreadable {
            error,
            kept_as: Some(kept_as),
        } => tracing::warn!(
            file,
            kept_as,
            %error,
            "what your devices have said before the restart could not be read — your home \
             starts without it, and the old file has been kept"
        ),
        Found::Unreadable {
            error,
            kept_as: None,
        } => tracing::warn!(
            file,
            %error,
            "what your devices have said before the restart could not be read — your home \
             starts without it"
        ),
    }
}

/// The disk has failed for the first time.
pub(super) fn cannot_be_saved(file: &str, error: &io::Error) {
    tracing::warn!(
        file,
        %error,
        "what your devices say cannot be saved at the moment — make room on the disk: your home \
         goes on and tries again, but after a restart it would not know what has happened since"
    );
}

/// The disk works again.
pub(super) fn saved_again() {
    tracing::info!("what your devices say is saved again");
}

/// The server has been stopped, and the disk is not done.
pub(super) fn not_saved_in_time() {
    tracing::warn!(
        "saving what your devices have said takes too long: after the restart the last \
         minutes may be missing"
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
