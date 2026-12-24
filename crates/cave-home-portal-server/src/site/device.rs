// SPDX-License-Identifier: Apache-2.0
//! The page of a device.

use super::{Reader, Site};
use crate::answer::{self, Answer};
use crate::device::Device;
use crate::view;
use cave_home_portal::page::{Pages, Problem};
use cave_home_portal::serving;
use hyper::StatusCode;

impl Site {
    /// The page of the device `id`.
    pub(super) fn device(&self, reader: &Reader, id: &str) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let Some(device) = Device::of(&self.home, &self.changes, id) else {
            return reader.problem(Problem::NoDevice);
        };
        let token = signed_in.cookie.form_token();
        let html = device.page(&Pages {
            alarms: &view::alarms(&self.home, &self.changes),
            ..reader.pages(&token)
        });
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }
}
