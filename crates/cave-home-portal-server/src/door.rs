// SPDX-License-Identifier: Apache-2.0
//! What stands between a connection and the pages.
//!
//! Every request goes through here, and so does its answer. [`Site`] knows nothing of
//! encryption, proxies and names: it gets a request that says what is so, with `Host`
//! as the browser has it, and the address of whoever has sent it.
//!
//! # Cookies
//!
//! Over HTTPS the cookies of the home have a name that begins with `__Host-` or
//! `__Secure-` and are `Secure` (draft-ietf-httpbis-rfc6265bis, section 4.1.3). A
//! browser takes such a cookie from an encrypted page only. The names are changed
//! here, on the way in and on the way out, but for that of a session, which is known by
//! both ([`crate::sessions`]). One of ours without that beginning does not count: it
//! was sent over a plain connection some time, where others can read it, or was put
//! there by somebody else. Nor does one with it on a plain connection.
//!
//! # Origin
//!
//! A form for the encrypted page that says that it comes from a plain one is not from
//! the home, even if the name is the same: anybody on the way can have written that
//! page. It is treated like one that has no address, `null`.

use crate::answer::{self, Answer};
use crate::entrance::{Entrance, Known, Plain, Trust};
use crate::forwarded;
use crate::language;
use crate::sessions::{Cookie, NAME, PlainCookies, Way};
use crate::settings::Log;
use crate::site::Site;
use crate::words;
use cave_home_portal::page::Pages;
use cave_home_portal::serving::{self, SIGN_IN};
use cave_home_portal::trust::{System, TrustView};
use cave_home_sign_in::counted_as;
use cave_home_tls::Name;
use hyper::body::Incoming;
use hyper::header::{
    COOKIE, HOST, HeaderMap, HeaderValue, LOCATION, ORIGIN, SET_COOKIE, STRICT_TRANSPORT_SECURITY,
    USER_AGENT,
};
use hyper::{Method, Request, StatusCode};
use parking_lot::Mutex;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;

/// The cookies of the home begin like this.
const OURS: &str = "cave-home-";

/// In front of the name of a cookie that is for the whole home, and of one that is
/// for a part of it.
const FOR_ALL: &str = "__Host-";
const FOR_A_PART: &str = "__Secure-";

/// How long the log says nothing more about the same thing.
const BETWEEN_LINES: Duration = Duration::from_secs(60 * 60);

/// As much of a name goes to the log.
const LONGEST_NAME: usize = 100;

/// How long a browser remembers that there is only HTTPS: a month. It hears it anew
/// with every answer, and a mistake is over at some time.
const REMEMBERS: &str = "max-age=2592000";
const FORGETS: &str = "max-age=0";

/// The other end of a connection.
#[derive(Debug, Clone, Copy)]
pub struct Peer {
    pub address: IpAddr,
    pub is_encrypted: bool,
}

/// Who has sent a request.
struct Caller {
    address: IpAddr,
    /// Whether nobody between them and the home can read along, or, behind a proxy,
    /// between them and the proxy.
    is_encrypted: bool,
    /// Whether a proxy of the household says so, and sees to the encryption.
    is_for_a_proxy: bool,
    /// The home as they name it.
    host: String,
}

/// The way to the pages of a home.
pub struct Door {
    site: Arc<Site>,
    entrance: Entrance,
    log: Log,
    said_name: Quiet,
    said_proxy: Quiet,
    said_silent: Quiet,
}

/// When the log was told of something last.
#[derive(Default)]
struct Quiet(Mutex<Option<Instant>>);

impl Quiet {
    /// Whether that is long enough ago. Then it is now.
    fn is_over(&self) -> bool {
        let now = Instant::now();
        let mut said = self.0.lock();
        let is_over = said.is_none_or(|said| now.saturating_duration_since(said) >= BETWEEN_LINES);
        if is_over {
            *said = Some(now);
        }
        drop(said);
        is_over
    }
}

impl Door {
    pub fn new(site: Arc<Site>, entrance: Entrance, log: Log) -> Self {
        Self {
            site,
            entrance,
            log,
            said_name: Quiet::default(),
            said_proxy: Quiet::default(),
            said_silent: Quiet::default(),
        }
    }

    pub fn acceptor(&self) -> Option<TlsAcceptor> {
        self.entrance.encryption.clone()
    }

    /// The answer to `request`, which has come from `peer`.
    pub async fn answer(&self, peer: Peer, mut request: Request<Incoming>) -> Answer {
        // Before everything that is for browsers: a station has no name of the home that
        // could be wrong, and no HTTPS it could be led to.
        let slot = self.entrance.deliveries.at(&request);
        if let Some(slot) = slot.filter(|slot| slot.is_brought(&request)) {
            return slot.answer(peer.address, request).await;
        }
        let Some(caller) = self.caller(peer, request.headers()) else {
            return answer::nothing(StatusCode::BAD_REQUEST);
        };
        let known = self.entrance.known.get();
        if let Some(refused) = self.look_at_the_name(&caller, &known, &request) {
            return refused;
        }
        if let Some(elsewhere) = self.led_on(&caller, &request) {
            return elsewhere;
        }
        if let Some(answer) = self.trust(&caller, &request) {
            return answer;
        }
        let headers = request.headers_mut();
        if let Ok(host) = HeaderValue::from_str(&caller.host) {
            headers.insert(HOST, host);
        }
        // Whoever signs out on the encrypted page wants to be out on the plain one too.
        let on_the_plain_page: PlainCookies = Cookie::of(headers)
            .into_iter()
            .filter(|cookie| caller.is_encrypted && cookie.way() == Way::Plain)
            .collect::<Vec<_>>()
            .into();
        bring_in(headers, caller.is_encrypted);
        if caller.is_encrypted && headers.get_all(ORIGIN).iter().any(is_plain) {
            headers.insert(ORIGIN, HeaderValue::from_static("null"));
        }
        let way = if caller.is_encrypted {
            Way::Encrypted
        } else {
            Way::Plain
        };
        request.extensions_mut().insert(way);
        request.extensions_mut().insert(on_the_plain_page);
        let address = counted_as(caller.address);
        let mut answer = self.site.answer(address, request).await;
        if caller.is_encrypted {
            send_out(answer.headers_mut());
            // They would not let anybody past the warning about another certificate.
            let name = Name::before_the_port(&caller.host).ok();
            let is_vouched_for = caller.is_for_a_proxy
                || name.is_some_and(|name| known.vouched_for.iter().any(|one| one.covers(&name)));
            if let Some(remembers) = self.entrance.remembers_https.filter(|_| is_vouched_for) {
                let value = if remembers { REMEMBERS } else { FORGETS };
                let value = HeaderValue::from_static(value);
                answer
                    .headers_mut()
                    .insert(STRICT_TRANSPORT_SECURITY, value);
            }
        }
        answer
    }

    /// Who asks, `None` if the request does not say what for.
    fn caller(&self, peer: Peer, headers: &HeaderMap) -> Option<Caller> {
        let mut hosts = headers.get_all(HOST).iter();
        let host = hosts.next()?.to_str().ok()?.to_owned();
        if hosts.next().is_some() {
            return None;
        }
        let mut caller = Caller {
            address: peer.address,
            is_encrypted: peer.is_encrypted,
            is_for_a_proxy: false,
            host,
        };
        let proxies = &self.entrance.proxies;
        // Every proxy says for whom it asks. Without that it is somebody who has its
        // address, or lives in its network, and opens the page.
        let is_forwarded = headers.contains_key(forwarded::FOR);
        if is_forwarded && proxies.iter().any(|proxy| proxy.has(peer.address)) {
            let said = forwarded::read(headers, peer.address, proxies);
            caller.address = said.address;
            if let Some(is_encrypted) = said.is_encrypted {
                caller.is_encrypted = is_encrypted;
                caller.is_for_a_proxy = true;
            } else if self.is_led_on() && !peer.is_encrypted && self.said_silent.is_over() {
                let line = words::silent_proxy(peer.address.to_canonical());
                self.log.line(&line);
            }
            if let Some(host) = said.host {
                caller.host = host;
            }
        } else if is_forwarded && self.said_proxy.is_over() {
            let line = words::unknown_proxy(peer.address.to_canonical());
            self.log.line(&line);
        }
        Some(caller)
    }

    /// The answer for somebody who has come under a name that is not one of the home,
    /// if the home knows all of its names.
    ///
    /// A page of somebody else can have its name lead to the hub, and is then a page of
    /// that name for the browser. It cannot do that with an address, nor with a name
    /// that nobody in the internet can have.
    fn look_at_the_name<B>(
        &self,
        caller: &Caller,
        known: &Known,
        request: &Request<B>,
    ) -> Option<Answer> {
        let name = Name::before_the_port(&caller.host).ok();
        let is_ours = name.is_some_and(|name| {
            name.is_only_in_a_home() || known.names.iter().any(|known| known.covers(&name))
        });
        // The page that says so needs its style sheet.
        if is_ours || is_part_of_a_page(request.uri().path()) {
            return None;
        }
        if self.said_name.is_over() {
            let name: String = caller.host.chars().take(LONGEST_NAME).collect();
            self.log.line(&if known.are_all {
                words::was_not_shown(&name)
            } else {
                words::does_not_know(&name)
            });
        }
        known.are_all.then(|| {
            let scheme = if self.is_led_on() { "https" } else { "http" };
            let address = format!("{scheme}://{}/", known.address);
            let html = self.with_pages(request.headers(), |pages| pages.unknown_name(&address));
            answer::page(StatusCode::MISDIRECTED_REQUEST, html)
        })
    }

    fn is_led_on(&self) -> bool {
        self.entrance.plain == Plain::LedOn && self.entrance.encryption.is_some()
    }

    /// The way to the encrypted page, for a plain request that is not answered.
    ///
    /// It is not to be kept: a home can go back to plain connections. What a form has
    /// brought is not sent on, and nobody looks at it.
    fn led_on<B>(&self, caller: &Caller, request: &Request<B>) -> Option<Answer> {
        let path = request.uri().path();
        let is_needed_before =
            path == serving::TRUST || path == serving::TRUST_FILE || is_part_of_a_page(path);
        if caller.is_encrypted || !self.is_led_on() || is_needed_before {
            return None;
        }
        let is_a_look = matches!(*request.method(), Method::GET | Method::HEAD);
        let (status, path) = if is_a_look {
            let path = request.uri().path_and_query();
            let path = path.map_or(serving::HOME, |path| path.as_str());
            (StatusCode::TEMPORARY_REDIRECT, path)
        } else {
            (StatusCode::SEE_OTHER, SIGN_IN)
        };
        let mut answer = answer::see_other(serving::HOME);
        *answer.status_mut() = status;
        let at = |path: &str| HeaderValue::from_str(&format!("https://{}{path}", caller.host));
        // A path with letters that cannot stand in a header leads to the beginning.
        let Ok(address) = at(path).or_else(|_| at(serving::HOME)) else {
            return Some(answer::nothing(StatusCode::BAD_REQUEST));
        };
        answer.headers_mut().insert(LOCATION, address);
        // The rest of a form may still be on its way.
        Some(if is_a_look {
            answer
        } else {
            answer::last(answer)
        })
    }

    /// The page about the authority of the home, and its file.
    fn trust<B>(&self, caller: &Caller, request: &Request<B>) -> Option<Answer> {
        let trust = self.entrance.trust.as_ref()?;
        if !matches!(*request.method(), Method::GET | Method::HEAD) {
            return None;
        }
        let path = request.uri().path();
        if path != serving::TRUST && path != serving::TRUST_FILE {
            return None;
        }
        let Trust::Kept {
            certificate,
            title,
            fingerprint,
            thumbprint,
        } = trust.as_ref()
        else {
            let html = self.with_pages(request.headers(), |pages| pages.no_trust());
            return Some(answer::page(StatusCode::SERVICE_UNAVAILABLE, html));
        };
        if path == serving::TRUST_FILE {
            let answer = answer::bytes(serving::TRUST_FILE_TYPE, certificate.clone());
            return Some(answer);
        }
        let says = request.headers().get(USER_AGENT);
        let says = says.and_then(|says| says.to_str().ok());
        let address = format!("https://{}/", caller.host);
        let html = self.with_pages(request.headers(), |pages| {
            pages.trust(TrustView {
                title,
                fingerprint,
                thumbprint,
                address: &address,
                system: says.and_then(System::of),
            })
        });
        Some(answer::page(StatusCode::OK, html))
    }

    /// What `make` makes of the pages for whoever has sent `headers`.
    fn with_pages(&self, headers: &HeaderMap, make: impl FnOnce(Pages<'_>) -> String) -> String {
        let lang = language::of_reader(headers);
        make(Pages {
            theme: &self.site.theme(lang),
            lang,
            form_token: "",
            alarms: &[],
            refused: None,
        })
    }
}

/// Whether `path` is one of the files that every page needs, in which nothing of the
/// home stands.
fn is_part_of_a_page(path: &str) -> bool {
    path.starts_with("/assets/")
}

fn is_plain(origin: &HeaderValue) -> bool {
    let scheme = b"http://";
    let origin = origin.as_bytes();
    let beginning = origin.get(..scheme.len());
    beginning.is_some_and(|beginning| beginning.eq_ignore_ascii_case(scheme))
}

/// Give the cookies of a request the names that the pages know, and take out those of
/// ours that do not belong to the way on which it has come.
fn bring_in(headers: &mut HeaderMap, is_encrypted: bool) {
    let lines: Vec<HeaderValue> = headers.get_all(COOKIE).iter().cloned().collect();
    headers.remove(COOKIE);
    for line in lines {
        let pairs = line.as_bytes().split(|byte| *byte == b';');
        let pairs = pairs.filter_map(|pair| cookie_in(pair.trim_ascii(), is_encrypted));
        let line = pairs.collect::<Vec<_>>().join(&b"; "[..]);
        if let Ok(line) = HeaderValue::from_bytes(&line) {
            headers.append(COOKIE, line);
        }
    }
}

/// `pair`, a name and a value, as the pages get it, `None` if it does not count.
fn cookie_in(pair: &[u8], is_encrypted: bool) -> Option<&[u8]> {
    let is_ours = |pair: &[u8]| pair.starts_with(OURS.as_bytes());
    let prefixes = [FOR_ALL, FOR_A_PART].map(str::as_bytes);
    let mut inside = prefixes
        .into_iter()
        .filter_map(|prefix| pair.strip_prefix(prefix));
    let Some(inside) = inside.find(|inside| is_ours(inside)) else {
        return (!is_encrypted || !is_ours(pair)).then_some(pair);
    };
    let is_of_a_session = inside.split(|byte| *byte == b'=').next() == Some(NAME.as_bytes());
    // That one is known by its whole name.
    is_encrypted.then_some(if is_of_a_session { pair } else { inside })
}

/// Give the cookies in an answer over HTTPS the names for that.
fn send_out(headers: &mut HeaderMap) {
    let cookies: Vec<HeaderValue> = headers.get_all(SET_COOKIE).iter().cloned().collect();
    headers.remove(SET_COOKIE);
    for cookie in cookies {
        let cookie = cookie.to_str().unwrap_or_default();
        let is_for_all = cookie.split(';').any(|part| part.trim() == "Path=/");
        let prefix = if is_for_all { FOR_ALL } else { FOR_A_PART };
        if let Ok(cookie) = HeaderValue::from_str(&format!("{prefix}{cookie}; Secure")) {
            headers.append(SET_COOKIE, cookie);
        }
        // The one of the plain page goes with it.
        if cookie == Cookie::for_nobody() {
            headers.extend(HeaderValue::from_str(cookie).map(|cookie| (SET_COOKIE, cookie)));
        }
    }
}
