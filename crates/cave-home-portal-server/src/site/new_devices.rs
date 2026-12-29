// SPDX-License-Identifier: Apache-2.0
//! The page about what the hub has found.

use super::{Reader, Site, form, found_at};
use crate::answer::{self, Answer};
use crate::limits::TIME_FOR_A_MOTOR;
use crate::message::Message;
use crate::refusal::Refusal;
use cave_home_portal::page::{DeviceSignIn, NewDevicesView, Problem};
use cave_home_portal::serving::{self, field};
use hyper::body::Incoming;
use hyper::{Request, StatusCode};
use tokio::time::timeout;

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
            was_added: reader.message == Some(Message::Added),
            device_sign_in: DeviceSignIn {
                address: &found_at(host, &self.hub_address.get()),
                name: &self.device_name,
                password_file: &self.password_file,
            },
        });
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }

    /// Somebody has pressed the button of a new device. The page is there once more
    /// then, and says what has come of it.
    pub(super) async fn add_device(
        &self,
        reader: &Reader,
        host: &str,
        request: Request<Incoming>,
    ) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        if !self.origins.is_home(request.headers(), host) {
            return back_with(Message::Refused(Problem::OldPage));
        }
        let form = form(request, &[signed_in.cookie]).await;
        let form = form.filter(|form| form.field(field::ACTION) == Some(serving::ADD));
        let Some(id) = form.as_ref().and_then(|form| form.field(field::ENTITY)) else {
            return back_with(Message::Refused(Problem::OldPage));
        };
        // A bridge that is asked for its key may take a while.
        let added = timeout(TIME_FOR_A_MOTOR, self.new_devices.add(id)).await;
        let refusal = match added {
            Ok(Ok(())) => return back_with(Message::Added),
            Ok(Err(refused)) => Refusal {
                problem: refused.problem,
                reason: refused.reason,
            },
            Err(_) => Refusal::no_answer(Problem::SilentDevice, id, TIME_FOR_A_MOTOR),
        };
        self.refusals.tell(&refusal);
        back_with(Message::Refused(refusal.problem))
    }
}

/// Back to the page, which says `message` once. It has no script that would want to
/// hear it at once.
fn back_with(message: Message) -> Answer {
    let page = serving::NEW_DEVICES;
    answer::with_cookie(answer::see_other(page), &message.cookie(page))
}
