// SPDX-License-Identifier: Apache-2.0
//! The page of a device.

use super::{Reader, Site};
use crate::answer::{self, Answer};
use crate::device::Device;
use cave_home_portal::page::{Pages, Problem};
use cave_home_portal::serving::{self, Address};
use cave_home_portal::theme::Theme;
use hyper::StatusCode;
use hyper::header::{HeaderValue, LOCATION};

impl Site {
    /// The page of the device `id`.
    pub(super) fn device(&self, reader: Reader, id: &str) -> Answer {
        let Some(signed_in) = self.sessions.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let Some(device) = Device::of(&self.home, id) else {
            return reader.problem(Problem::NoDevice);
        };
        let html = device.page(&Pages {
            theme: &Theme::default_in(reader.lang),
            lang: reader.lang,
            form_token: &signed_in.cookie.form_token(),
        });
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }
}

/// Send the browser back to the page a form is from.
pub(super) fn back_to(address: &Address) -> Answer {
    let mut answer = answer::see_other(serving::HOME);
    if let Ok(address) = HeaderValue::from_str(&address.path()) {
        answer.headers_mut().insert(LOCATION, address);
    }
    answer
}
