// SPDX-License-Identifier: Apache-2.0
//! The page with the next days.

use super::{Reader, Site};
use crate::answer::{self, Answer};
use crate::days::{self, Ahead};
use cave_home_portal::page::DaysView;
use cave_home_portal::serving;
use hyper::StatusCode;

impl Site {
    /// What is in the calendars for the next days.
    pub(super) async fn next_days(&self, reader: &Reader) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let Ahead {
            days,
            silent,
            is_all,
        } = days::of(&self.home).await;
        // It has no form.
        let html = reader.pages("").days(&DaysView {
            days: &days,
            silent: &silent,
            is_all,
        });
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }
}
