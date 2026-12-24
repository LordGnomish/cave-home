// SPDX-License-Identifier: Apache-2.0
//! The page of a device.

use super::{Reader, Site};
use crate::answer::{self, Answer};
use crate::device::Device;
use crate::view;
use cave_home_portal::page::{Pages, Problem};
use cave_home_portal::past::Span;
use cave_home_portal::serving;
use hyper::StatusCode;

impl Site {
    /// The page of the device `id`, with what it has done in the time `span`.
    pub(super) async fn device(&self, reader: &Reader, id: &str, span: Span) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let Some(device) = Device::of(&self.home, &self.changes, id) else {
            return reader.problem(Problem::NoDevice);
        };
        let past = device.past(&self.home, &self.past, span).await;
        let token = signed_in.cookie.form_token();
        let pages = Pages {
            alarms: &view::alarms(&self.home, &self.changes),
            ..reader.pages(&token)
        };
        let html = device.page(&pages, past.as_ref());
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }
}
