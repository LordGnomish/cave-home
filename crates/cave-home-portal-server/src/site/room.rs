// SPDX-License-Identifier: Apache-2.0
//! The page of a room.

use super::{Reader, Site};
use crate::answer::{self, Answer};
use crate::view::View;
use cave_home_portal::page::{Pages, Problem, RoomView};
use cave_home_portal::serving;
use cave_home_portal::theme::Theme;
use hyper::StatusCode;

impl Site {
    /// The page of the room `id`.
    pub(super) fn room(&self, reader: &Reader, id: &str) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let view = View::of(&self.home);
        let Some(room) = view.home.area(id) else {
            return reader.problem(Problem::NoRoom);
        };
        let html = Pages {
            theme: &Theme::default_in(reader.lang),
            lang: reader.lang,
            form_token: &signed_in.cookie.form_token(),
        }
        .room(&RoomView {
            room,
            devices: &view.home.entities_in(id),
            states: &view.states,
        });
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }
}
