// SPDX-License-Identifier: Apache-2.0
//! Signing out.

use super::{Reader, Site, form};
use crate::answer::{self, Answer};
use crate::sessions::Cookie;
use cave_home_portal::page::{Pages, Problem};
use cave_home_portal::serving::{self, SignOut, field};
use cave_home_portal::theme::Theme;
use hyper::body::Incoming;
use hyper::{Request, StatusCode};

impl Site {
    /// The page for signing out.
    pub(super) fn way_out(&self, reader: &Reader) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let html = Pages {
            theme: &Theme::default_in(reader.lang),
            lang: reader.lang,
            form_token: &signed_in.cookie.form_token(),
        }
        .sign_out();
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }

    /// Somebody has pressed one of the buttons on it. With a session its pages
    /// end as well, and those that are still open somewhere lead to the page
    /// for signing in.
    pub(super) async fn sign_out(
        &self,
        reader: &Reader,
        host: &str,
        request: Request<Incoming>,
    ) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        if !self.origins.is_home(request.headers(), host) {
            return reader.problem(Problem::OldPage);
        }
        let id = signed_in.id;
        let form = form(request, &[signed_in.cookie]).await;
        let word = form.as_ref().and_then(|form| form.field(field::ACTION));
        match word.and_then(SignOut::from_word) {
            Some(SignOut::Here) => {
                self.sessions.end(id);
                self.streams.end_of(id);
            }
            Some(SignOut::Everywhere) => {
                self.sessions.end_all();
                self.streams.end_all();
            }
            None => return reader.problem(Problem::OldPage),
        }
        answer::with_cookie(answer::see_other(serving::SIGN_IN), &Cookie::for_nobody())
    }
}
