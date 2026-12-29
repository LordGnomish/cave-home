// SPDX-License-Identifier: Apache-2.0
//! The page of a list.

use super::{Reader, Site, form};
use crate::answer::{self, Answer};
use crate::lists::List;
use cave_home_portal::page::{ListView, Problem};
use cave_home_portal::serving;
use hyper::body::Incoming;
use hyper::{Request, StatusCode};

impl Site {
    /// The page at `path`.
    pub(super) async fn list(&self, reader: &Reader, path: &str) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let list = serving::list_of(path).and_then(|id| List::of(&self.home, id));
        let Some(list) = list else {
            return reader.problem(Problem::NoPage);
        };
        let read = list.entries(&self.home).await;
        let (entries, is_all) = read.map_or((None, true), |(all, is_all)| (Some(all), is_all));
        let token = signed_in.cookie.form_token();
        let html = reader.pages(&token).list_page(&ListView {
            id: &list.id,
            name: &list.name,
            entries: entries.as_deref(),
            is_all,
        });
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }

    /// Somebody has pressed a button on it.
    pub(super) async fn write_on_a_list(
        &self,
        reader: &Reader,
        host: &str,
        request: Request<Incoming>,
    ) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let path = request.uri().path().to_owned();
        let list = serving::list_of(&path).and_then(|id| List::of(&self.home, id));
        let Some(list) = list else {
            return reader.problem(Problem::NoPage);
        };
        if !self.origins.is_home(request.headers(), host) {
            return reader.refused(Problem::OldPage, &path);
        }
        let Some(form) = form(request, &[signed_in.cookie]).await else {
            return reader.refused(Problem::OldPage, &path);
        };
        let turn = self.lists.lock().await;
        let done = list.carry_out(&self.home, |name| form.field(name)).await;
        drop(turn);
        match done {
            Ok(()) => answer::see_other(&path),
            Err(refusal) => {
                self.refusals.tell(&refusal);
                reader.refused(refusal.problem, &path)
            }
        }
    }
}
