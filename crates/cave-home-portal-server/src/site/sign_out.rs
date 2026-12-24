// SPDX-License-Identifier: Apache-2.0
//! Signing out.

use super::{Reader, Site, form};
use crate::answer::{self, Answer};
use crate::message::Message;
use crate::sessions::{Cookie, PlainCookies};
use cave_home_portal::page::Problem;
use cave_home_portal::serving::{self, SignOut, field};
use hyper::body::Incoming;
use hyper::{Request, StatusCode};
use std::time::SystemTime;

impl Site {
    /// The page for signing out.
    pub(super) fn way_out(&self, reader: &Reader) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let token = signed_in.cookie.form_token();
        let html = reader.pages(&token).sign_out();
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }

    /// Somebody has pressed one of the buttons on it. With a session its pages
    /// end as well, and those that are still open somewhere lead to the page
    /// for signing in. The answer waits until that is written down
    /// ([`crate::register`]). When it cannot be, the page for signing in says so.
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
            return reader.refused(Problem::OldPage, serving::SIGN_OUT);
        }
        let id = signed_in.id;
        let others: PlainCookies = request.extensions().get().cloned().unwrap_or_default();
        let form = form(request, &[signed_in.cookie]).await;
        let word = form.as_ref().and_then(|form| form.field(field::ACTION));
        let one = match word.and_then(SignOut::from_word) {
            Some(SignOut::Here) => Some(id),
            Some(SignOut::Everywhere) => None,
            None => return reader.refused(Problem::OldPage, serving::SIGN_OUT),
        };
        let mut is_for_good = self.register.sign_out(one, SystemTime::now()).await;
        if one.is_some() {
            // That one may have ended before.
            if let Some(other) = self.find(others.get()) {
                let other = Some(other.id);
                is_for_good &= self.register.sign_out(other, SystemTime::now()).await;
            }
        }
        let answer = if is_for_good {
            answer::see_other(serving::SIGN_IN)
        } else {
            answer::sign_in_once_more(Message::OutForNow)
        };
        answer::with_cookie(answer, &Cookie::for_nobody())
    }
}
