// SPDX-License-Identifier: Apache-2.0
//! Which address is answered with what.

use crate::answer::{self, Answer};
use crate::language;
use crate::settings::{DeviceAccess, Log};
use crate::sign_in::SignIn;
use cave_home_hub::Home;
use cave_home_portal::label::Lang;
use cave_home_portal::page::{Pages, Problem};
use cave_home_portal::serving;
use cave_home_portal::theme::Theme;
use hyper::body::Incoming;
use hyper::header::HOST;
use hyper::{Method, Request, StatusCode};
use std::net::IpAddr;

/// The pages of one home.
pub struct Site {
    pub sign_in: SignIn,
    pub device_sign_in: DeviceAccess,
    pub home: Home,
    pub log: Log,
}

impl Site {
    /// The answer to `request`, which came from `address`.
    pub async fn answer(&self, _address: IpAddr, request: Request<Incoming>) -> Answer {
        if !has_one_host(&request) {
            return answer::nothing(StatusCode::BAD_REQUEST);
        }
        let lang = language::of_reader(request.headers());
        // hyper leaves out the body of an answer to `HEAD`.
        let is_get = [Method::GET, Method::HEAD].contains(request.method());
        let file = is_get
            .then(|| serving::file(request.uri().path()))
            .flatten();
        file.map_or_else(|| problem(Problem::NoPage, lang), answer::file)
    }
}

/// The page about `what`.
fn problem(what: Problem, lang: Lang) -> Answer {
    let pages = Pages {
        theme: &Theme::default_in(lang),
        lang,
        // It has no form.
        form_token: "",
    };
    answer::problem(what, pages.problem(what))
}

/// Whether `request` says once which host it is for (RFC 9112, section 3.2).
fn has_one_host<B>(request: &Request<B>) -> bool {
    let mut hosts = request.headers().get_all(HOST).iter();
    hosts.next().is_some() && hosts.next().is_none()
}
