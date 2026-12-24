// SPDX-License-Identifier: Apache-2.0
//! Blinds, curtains and awnings: Window Covering (ZCL revision 8, 7.4).
//!
//! The home counts how far open a cover is, as Home Assistant does, and the
//! cluster how far closed. The attributes are those of `components/cover` of Home
//! Assistant 2026.12.3.

use cave_home_hub::command::Cover;
use cave_home_hub::feature::cover as can;
use cave_home_hub::{Attributes, BoxFuture, Command, Control, ControlError};
use serde_json::json;
use std::time::Duration;

use super::entities::Values;
use super::lights::refused;
use crate::mesh::{COVER, Covering, Eui64, LIFT, Mesh, TILT};

const OPEN: u8 = 0x00;
const CLOSE: u8 = 0x01;
const STOP: u8 = 0x02;
const GO_TO_LIFT: u8 = 0x05;
const GO_TO_TILT: u8 = 0x08;

/// How long a large one takes from one end to the other. Ours: one that reports
/// is not asked for the sake of this.
const WAY: Duration = Duration::from_secs(60);

const fn features(cover: Covering) -> u32 {
    let mut features = 0;
    if cover.lifts() {
        features |= can::OPEN | can::CLOSE | can::STOP;
    }
    if cover.knows_lift() {
        features |= can::SET_POSITION;
    }
    if cover.tilts() && (cover.knows_tilt() || !cover.lifts()) {
        features |= can::OPEN_TILT | can::CLOSE_TILT | can::STOP_TILT;
    }
    if cover.knows_tilt() {
        features |= can::SET_TILT_POSITION;
    }
    features
}

/// The classes of Home Assistant that say what the kinds of Table 7-41 are. There
/// is none for the screen of a projector.
pub const fn class(cover: Covering) -> Option<&'static str> {
    match cover.kind {
        0x00..=0x03 => Some("shade"),
        0x04 => Some("curtain"),
        0x05 => Some("awning"),
        0x06 => Some("shutter"),
        0x07 | 0x08 => Some("blind"),
        _ => None,
    }
}

/// The state of a cover, which is `unknown` if it does not know where it is.
pub fn state(cover: Covering, value: &Values<'_>) -> (String, Attributes) {
    let open = |knows: bool, attribute| {
        let closed = value(COVER, attribute).filter(|_| knows)?.as_u64()?;
        100_u64.checked_sub(closed)
    };
    let lift = open(cover.knows_lift(), LIFT);
    let tilt = open(cover.knows_tilt(), TILT);
    let counts = if cover.lifts() { lift } else { tilt };
    let state = match counts {
        Some(0) => "closed",
        Some(_) => "open",
        None => "unknown",
    };
    let is_closed = counts.map(|open| open == 0);
    let mut attributes = Attributes::from([
        ("supported_features".to_owned(), json!(features(cover))),
        ("is_closed".to_owned(), json!(is_closed)),
    ]);
    for (name, open) in [("current_position", lift), ("current_tilt_position", tilt)] {
        attributes.extend(open.map(|open| (name.to_owned(), json!(open))));
    }
    if cover.knows_tilt() {
        // Where the slats are when they are open, and when they are closed.
        attributes.insert("open_tilt_position".to_owned(), json!(100));
        attributes.insert("closed_tilt_positions".to_owned(), json!([0]));
    }
    (state.to_owned(), attributes)
}

/// The way to a cover.
pub struct Blind {
    pub mesh: Mesh,
    pub address: Eui64,
    pub endpoint: u8,
    pub cover: Covering,
}

impl Blind {
    async fn obey(&self, wanted: Cover) -> Result<(), ControlError> {
        let Self { cover, .. } = self;
        let closed = |open: cave_home_hub::command::Percent| vec![100 - open.get()];
        let (command, payload) = match wanted {
            Cover::Open if cover.lifts() => (OPEN, vec![]),
            Cover::Close if cover.lifts() => (CLOSE, vec![]),
            Cover::Stop | Cover::StopTilt => (STOP, vec![]),
            Cover::Position(open) if cover.knows_lift() => (GO_TO_LIFT, closed(open)),
            // The slats alone: open and close would move the whole blind.
            Cover::OpenTilt if cover.knows_tilt() => (GO_TO_TILT, vec![0]),
            Cover::CloseTilt if cover.knows_tilt() => (GO_TO_TILT, vec![100]),
            Cover::OpenTilt if cover.tilts() && !cover.lifts() => (OPEN, vec![]),
            Cover::CloseTilt if cover.tilts() && !cover.lifts() => (CLOSE, vec![]),
            Cover::TiltPosition(open) if cover.knows_tilt() => (GO_TO_TILT, closed(open)),
            _ => return Err(ControlError::NotSupported),
        };
        let sent = self
            .mesh
            .command(self.address, self.endpoint, COVER, command, &payload)
            .await;
        sent.map_err(refused)?;
        // One that does not report says then where it has got to.
        self.mesh.look_after(self.address, self.endpoint, WAY);
        Ok(())
    }
}

impl Control for Blind {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            match command {
                Command::Cover(wanted) => self.obey(wanted).await,
                _ => Err(ControlError::NotSupported),
            }
        })
    }
}
