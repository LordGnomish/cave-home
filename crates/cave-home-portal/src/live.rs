// SPDX-License-Identifier: Apache-2.0
//! What the server sends to an open page: events in the format of
//! `text/event-stream` (WHATWG HTML, "Server-sent events"), each a whole one
//! that is written to the stream as it is.
//!
//! - [`device_changed`]: a device has another state. The page of that device
//!   gets [`panel_changed`] instead.
//! - [`alarm_changed`]: there is smoke, gas or water where none should be, or it
//!   is over.
//! - [`HOME_CHANGED`]: a device or a room came, went, or has another name or
//!   place. The page loads itself again and takes over what is different.
//! - [`STILL_THERE`]: nothing has happened for [`LONGEST_SILENCE`]. A stream
//!   also begins with it, because for Firefox it is only open when something of
//!   it has arrived.
//!
//! The page asks for the stream after it was loaded, and as soon as the
//! stream is there it looks once whether something has changed in between.
//! So a stream must get every change from the moment its headers are sent.
//! After that the order of the events is all that counts: the last one about
//! a device wins.
//!
//! Every page has a stream of its own, because a tile has the language and
//! the form token of its reader in it. A stream only speaks of what is on its
//! page ([`crate::serving::Address::events`]). Over HTTP/1.1 a browser opens at most
//! six connections to one server, and every open page holds one of them.

use crate::area::Entity;
use crate::moment::Moment;
use crate::page::{ALARM, Pages};
use crate::viewmodel::EntityState;
use std::fmt::Write;
use std::time::Duration;

/// How long the server may be silent on a stream before it sends
/// [`STILL_THERE`].
///
/// Nobody tells a page that the hub lost its power or that the phone left the
/// house. It notices by hearing nothing for longer than this.
pub const LONGEST_SILENCE: Duration = Duration::from_secs(15);

/// How long a page waits for an event before it says that the connection is
/// lost: two times the longest silence, and some time for a slow network.
pub(crate) const PATIENCE: Duration = Duration::from_secs(40);

/// The home is there and has nothing to say. It is the first event of every
/// stream.
pub const STILL_THERE: &str = "event: here\ndata:\n\n";

/// The home has other devices, rooms or names than before.
pub const HOME_CHANGED: &str = "event: home\ndata:\n\n";

/// A device has another state: its id and its new tile ([`Pages::tile`]), as
/// JSON in one line.
///
/// `state` is as in [`crate::page::HomeView::states`]. The page puts the tile
/// wherever it shows the device, and loads itself again when that is nowhere.
#[must_use]
pub fn device_changed(pages: &Pages<'_>, entity: &Entity, state: Option<&EntityState>) -> String {
    changed(&entity.id, &pages.tile(entity, state))
}

/// The same for the page of that device alone: its id and all of what the page
/// says about it ([`Pages::panel`]). `since` is when its state has changed.
#[must_use]
pub fn panel_changed(
    pages: &Pages<'_>,
    device: &Entity,
    state: Option<&EntityState>,
    since: Option<Moment>,
) -> String {
    changed(&device.id, &pages.panel(device, state, since))
}

/// There is another danger than before, or one less ([`Pages::alarm`]). Every
/// page is told, wherever the sensor is. For the page this is a change like that
/// of a device.
#[must_use]
pub fn alarm_changed(pages: &Pages<'_>) -> String {
    changed(ALARM, &pages.alarm())
}

fn changed(entity: &str, html: &str) -> String {
    let mut event = String::from("data: {\"entity\":");
    json_string(&mut event, entity);
    event.push_str(",\"html\":");
    json_string(&mut event, html);
    event.push_str("}\n\n");
    event
}

/// `text` as a string of JSON (RFC 8259, section 7). The control characters
/// have to be escaped, the ends of lines among them, so it is always one line.
fn json_string(json: &mut String, text: &str) {
    json.push('"');
    for character in text.chars() {
        match character {
            '"' => json.push_str("\\\""),
            '\\' => json.push_str("\\\\"),
            control if control < ' ' => {
                // Writing to a string does not fail.
                let _ = write!(json, "\\u{:04x}", u32::from(control));
            }
            other => json.push(other),
        }
    }
    json.push('"');
}
