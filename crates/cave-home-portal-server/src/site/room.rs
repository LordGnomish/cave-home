// SPDX-License-Identifier: Apache-2.0
//! The page of a room.

use super::{Reader, Site};
use crate::answer::{self, Answer};
use crate::names;
use crate::view::{self, View};
use cave_home_portal::page::{Pages, Problem, RoomView};
use cave_home_portal::serving;
use hyper::StatusCode;

impl Site {
    /// The page of the room `id`.
    pub(super) fn room(&self, reader: &Reader, id: &str) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let view = View::of(&self.home).with(&self.changes);
        let Some(room) = view.home.area(id) else {
            return reader.problem(Problem::NoRoom);
        };
        let token = signed_in.cookie.form_token();
        let alarms = &view::alarms(&self.home, &self.changes);
        let pages = Pages {
            alarms,
            ..reader.pages(&token)
        };
        let html = pages.room(&RoomView {
            room,
            devices: &view.home.entities_in(id),
            states: &view.states,
            is_empty: names::is_empty(&self.home, id),
        });
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }
}
