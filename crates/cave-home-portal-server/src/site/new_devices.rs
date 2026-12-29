// SPDX-License-Identifier: Apache-2.0
//! The page about what the hub has found.

use super::{Reader, Site, found_at};
use crate::answer::{self, Answer};
use cave_home_portal::page::{DeviceSignIn, NewDevicesView, Problem};
use cave_home_portal::serving;
use hyper::StatusCode;

impl Site {
    /// The page about new devices, for somebody who has found the home at `host`.
    pub(super) async fn new_devices(&self, reader: &Reader, host: &str) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let search = match self.new_devices.look().await {
            Ok(search) => search,
            Err(error) => {
                self.refusals.no_new_devices(&error.to_string());
                return reader.problem(Problem::Hub);
            }
        };
        let token = signed_in.cookie.form_token();
        let html = reader.pages(&token).new_devices(&NewDevicesView {
            search: &search,
            device_sign_in: DeviceSignIn {
                address: &found_at(host, &self.hub_address.get()),
                name: &self.device_name,
                password_file: &self.password_file,
            },
        });
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }
}
