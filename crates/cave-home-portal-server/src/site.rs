// SPDX-License-Identifier: Apache-2.0
//! Which request is answered with what (`cave_home_portal::serving`).

mod days;
mod device;
mod energy;
mod list;
mod new_devices;
mod room;
mod sign_out;

use crate::answer::{self, Answer};
use crate::asked::{self, Done};
use crate::changes::Changes;
use crate::codes::Codes;
use crate::energy::EnergySource;
use crate::events::Events;
use crate::form::Form;
use crate::language;
use crate::message::Message;
use crate::origin::Origins;
use crate::refusal::Refusals;
use crate::register::Register;
use crate::sessions::{Cookie, Sessions, SignedIn, Way};
use crate::settings::{HubAddress, NewDevices};
use crate::sign_in::{self, SignIn};
use crate::streams::Streams;
use crate::view::{self, View};
use cave_home_hub::Home;
use cave_home_portal::autogen::auto_dashboard;
use cave_home_portal::label::Lang;
use cave_home_portal::page::{DeviceSignIn, Entry, HomeView, Pages, Problem, Time};
use cave_home_portal::serving::{self, Address, field};
use cave_home_portal::theme::Theme;
use cave_home_portal::view_mode::{Surface, ViewMode};
use cave_home_sign_in::tries::{Tried, Tries};
use hyper::body::Incoming;
use hyper::header::{ACCEPT, HOST};
use hyper::{HeaderMap, Method, Request, StatusCode};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::SystemTime;

/// The pages of one home.
pub struct Site {
    /// What the home is called, if it has a name.
    pub name: Option<String>,
    pub sign_in: SignIn,
    /// What a person enters in a device: the address of the hub, which can
    /// change, the name, and the name of the file with the password.
    pub hub_address: HubAddress,
    pub device_name: String,
    pub password_file: String,
    pub new_devices: NewDevices,
    pub home: Home,
    pub changes: Arc<Changes>,
    pub sessions: Arc<Sessions>,
    pub streams: Arc<Streams>,
    pub register: Arc<Register>,
    pub tries: Tries,
    pub origins: Origins,
    pub refusals: Refusals,
    pub energy: Option<Arc<dyn EnergySource>>,
    /// How many codes each lock and each alarm has had.
    pub codes: Codes,
    /// Held by whoever writes on a list: two people can add the same at once.
    pub lists: tokio::sync::Mutex<()>,
}

/// Whoever has sent a request, as far as it says.
struct Reader {
    lang: Lang,
    /// How the pages look, with the name of the home.
    theme: Theme,
    /// How the request has come, as `crate::door` says.
    way: Way,
    cookies: Vec<Cookie>,
    /// What the page has to say about the form before.
    message: Option<Message>,
    /// Whether the browser shows the answer, and not the script of a page.
    sees_the_answer: bool,
}

impl Site {
    /// The answer to `request`, which came from `address`.
    pub async fn answer(&self, address: IpAddr, request: Request<Incoming>) -> Answer {
        let Some(host) = host(&request).map(str::to_owned) else {
            return answer::nothing(StatusCode::BAD_REQUEST);
        };
        let (path, headers) = (request.uri().path(), request.headers());
        let lang = language::of_reader(headers);
        let message = has_forms(path).then(|| Message::of(headers, path));
        let message = message.flatten();
        let reader = Reader {
            lang,
            theme: self.theme(lang),
            way: request.extensions().get().copied().unwrap_or_default(),
            cookies: Cookie::of(headers),
            message,
            sees_the_answer: is_for_a_page(headers),
        };
        match *request.method() {
            // hyper leaves out the body of an answer to `HEAD`.
            Method::GET | Method::HEAD => {
                let answer = match path {
                    serving::HOME => self.home(&reader, &host),
                    serving::DAYS => self.next_days(&reader).await,
                    serving::SIGN_IN => self.entrance(&reader),
                    serving::SIGN_OUT => self.way_out(&reader),
                    serving::NEW_DEVICES => self.new_devices(&reader, &host).await,
                    serving::EVENTS => match Address::of_events(request.uri().query()) {
                        Some(page) => self.events(reader, page, request.method() == Method::HEAD),
                        None => reader.problem(Problem::NoPage),
                    },
                    path if serving::list_of(path).is_some() => self.list(&reader, path).await,
                    path => match (Address::of(path), Time::of(path)) {
                        (Some(Address::Device(id)), _) => self.device(&reader, &id),
                        (Some(Address::Room(id)), _) => self.room(&reader, &id),
                        (_, Some(time)) => self.energy(&reader, time).await,
                        _ => serving::file(path)
                            .map_or_else(|| reader.problem(Problem::NoPage), answer::file),
                    },
                };
                if message.is_none() {
                    return answer;
                }
                // Whatever the answer is, that was the time to say it.
                answer::with_cookie(answer, &Message::no_cookie(path))
            }
            Method::POST => match path {
                serving::SIGN_IN => self.sign_in(address, reader, &host, request).await,
                serving::SIGN_OUT => self.sign_out(&reader, &host, request).await,
                serving::NEW_DEVICES => self.add_device(&reader, &host, request).await,
                serving::ACTION => self.action(reader, &host, request, Address::Home).await,
                path if serving::list_of(path).is_some() => {
                    self.write_on_a_list(&reader, &host, request).await
                }
                path => match Address::of(path) {
                    Some(page @ (Address::Device(_) | Address::Room(_))) => {
                        self.action(reader, &host, request, page).await
                    }
                    _ => reader.problem(Problem::NoPage),
                },
            },
            _ => reader.problem(Problem::NoPage),
        }
    }

    pub fn theme(&self, lang: Lang) -> Theme {
        let mut theme = Theme::default_in(lang);
        if let Some(name) = &self.name {
            theme.brand.clone_from(name);
        }
        theme
    }

    /// The page for signing in. Whoever is in already is led home: this address
    /// is what somebody keeps, or sends to the others.
    fn entrance(&self, reader: &Reader) -> Answer {
        if self.find(reader.cookies.clone()).is_some() {
            return answer::see_other(serving::HOME);
        }
        let name = self.sign_in.name();
        let entry = reader.message.and_then(|message| message.entry(name));
        reader.entrance(StatusCode::OK, entry.unwrap_or(Entry::First { name }))
    }

    /// Who comes with these cookies, `None` if nobody is signed in with one of
    /// them.
    fn find(&self, cookies: Vec<Cookie>) -> Option<SignedIn> {
        self.sessions.find(cookies, SystemTime::now())
    }

    /// The page of the home, for somebody who has found it at `host`.
    fn home(&self, reader: &Reader, host: &str) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let view = View::of(&self.home).with(&self.changes);
        let hub_address = self.hub_address.get();
        let token = signed_in.cookie.form_token();
        let alarms = &view::alarms(&self.home, &self.changes);
        let pages = Pages {
            alarms,
            ..reader.pages(&token)
        };
        let html = pages.home(&HomeView {
            home: &view.home,
            dashboard: &auto_dashboard(&view.home, reader.lang),
            states: &view.states,
            mode: ViewMode::resident(Surface::Portal),
            has_energy: self.energy_source().is_some(),
            device_sign_in: DeviceSignIn {
                address: &found_at(host, &hub_address),
                name: &self.device_name,
                password_file: &self.password_file,
            },
            has_calendars: crate::days::are_there(&self.home),
            lists: &crate::lists::links(&self.home),
        });
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }

    /// `answer`, and with it now and then the cookie, so that the browser keeps
    /// it.
    fn kept(&self, answer: Answer, signed_in: &SignedIn) -> Answer {
        if self.sessions.renew(signed_in.id) {
            let cookie = signed_in.cookie.for_somebody_signed_in();
            return answer::with_cookie(answer, &cookie);
        }
        answer
    }

    /// The stream of the open page `page`, or only its headers.
    fn events(&self, reader: Reader, page: Address, is_for_the_head: bool) -> Answer {
        let Some(signed_in) = self.find(reader.cookies) else {
            return answer::see_other(serving::SIGN_IN);
        };
        if is_for_the_head {
            return answer::events(None);
        }
        // From here on the page hears of everything, and only then it gets the
        // headers.
        let stream = self.streams.open(signed_in.id);
        if !self.sessions.touch(signed_in.id, SystemTime::now()) {
            // The session has ended just now, and with it the streams it had
            // until then.
            return answer::see_other(serving::SIGN_IN);
        }
        let token = signed_in.cookie.form_token();
        let (home, changes) = (self.home.clone(), self.changes.clone());
        let events = Events::new(stream, home, changes, reader.lang, token);
        answer::events(Some(events.of_page(page)))
    }

    /// Somebody has pressed a button on `page`, or has set or named something
    /// there.
    async fn action(
        &self,
        reader: Reader,
        host: &str,
        request: Request<Incoming>,
        page: Address,
    ) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let path = page.path();
        if !self.origins.is_home(request.headers(), host) {
            return reader.refused(Problem::OldPage, &path);
        }
        let Some(form) = form(request, &[signed_in.cookie]).await else {
            return reader.refused(Problem::OldPage, &path);
        };
        match asked::carry_out(&self.home, &self.codes, &page, &form).await {
            Ok(done) => {
                if done != Done::Asked {
                    self.streams.home_has_changed();
                }
                let is_gone = done == Done::Removed;
                answer::see_other(if is_gone { serving::HOME } else { &path })
            }
            Err(refusal) => {
                self.refusals.tell(&refusal);
                let device = form.field(field::ENTITY).unwrap_or_default().to_owned();
                // The question is on the page of the device.
                let path = match refusal.problem {
                    Problem::AskFirst => Address::Device(device).path(),
                    _ => path,
                };
                reader.refused(refusal.problem, &path)
            }
        }
    }

    /// Somebody has filled in the form for signing in.
    async fn sign_in(
        &self,
        address: IpAddr,
        reader: Reader,
        host: &str,
        request: Request<Incoming>,
    ) -> Answer {
        if !self.origins.is_home(request.headers(), host) {
            // The browser has not sent the cookie along, because the form comes
            // from another page. The answer must not bring a new one: it would
            // take the place of that one, and its reader would be signed out.
            return answer::see_other(serving::HOME);
        }
        let Some(form) = form(request, &reader.cookies).await else {
            // Whoever is in already has only opened an old page.
            if self.find(reader.cookies.clone()).is_some() {
                return answer::see_other(serving::HOME);
            }
            // A browser that keeps no cookies would not bring the message to
            // the next page either, so this one has it.
            if reader.cookies.is_empty() {
                let name = self.sign_in.name();
                return reader.entrance(StatusCode::FORBIDDEN, Entry::NoCookie { name });
            }
            return answer::sign_in_once_more(Message::Failed);
        };
        let password = form.field(field::PASSWORD).unwrap_or_default();
        let is_right = || sign_in::is_right(&self.sign_in, password);
        match self.tries.look_at(address, is_right).await {
            Tried::Right => {}
            Tried::Wrong => return answer::sign_in_once_more(Message::Wrong),
            Tried::WrongAgain => return answer::sign_in_once_more(Message::WrongAgain),
            Tried::NotNow => return answer::sign_in_once_more(Message::Later),
        }
        let Ok(cookie) = Cookie::new() else {
            return reader.problem(Problem::Hub);
        };
        let cookie = cookie.on(reader.way);
        if let Some(before) = self.find(reader.cookies) {
            self.sessions.end(before.id);
            self.streams.end_of(before.id);
        }
        for ended in self.sessions.begin(&cookie, &self.streams.sessions()) {
            self.streams.end_of(ended);
        }
        answer::with_cookie(
            answer::see_other(serving::HOME),
            &cookie.for_somebody_signed_in(),
        )
    }
}

impl Reader {
    /// The pages for this reader. Every page is made here, so that none of them
    /// is without the name of the home. Its forms have `form_token`.
    const fn pages<'a>(&'a self, form_token: &'a str) -> Pages<'a> {
        Pages {
            theme: &self.theme,
            lang: self.lang,
            form_token,
            alarms: &[],
            refused: match self.message {
                Some(Message::Refused(problem)) => Some(problem),
                _ => None,
            },
        }
    }

    /// The answer to a form that has led to nothing because of `problem`: back
    /// to the `page` it is from, which says so then, or for the script the page
    /// about the problem ([`serving`](cave_home_portal::serving)).
    fn refused(&self, problem: Problem, page: &str) -> Answer {
        if !self.sees_the_answer {
            return self.problem(problem);
        }
        let back = problem.place().map_or_else(
            || answer::see_other(page),
            |place| answer::see_other(&format!("{page}#{place}")),
        );
        answer::with_cookie(back, &Message::Refused(problem).cookie(page))
    }

    /// The page for signing in. Its form belongs to the cookie of the browser,
    /// or to a new one if it has none.
    fn entrance(&self, status: StatusCode, entry: Entry<'_>) -> Answer {
        let page = |cookie: &Cookie| {
            let html = self.pages(&cookie.form_token()).sign_in(entry);
            answer::page(status, html)
        };
        if let Some(cookie) = self.cookies.first() {
            return page(cookie);
        }
        Cookie::new().map_or_else(
            |_| self.problem(Problem::Hub),
            |cookie| answer::with_cookie(page(&cookie), &cookie.for_a_visitor()),
        )
    }

    /// The page about `what`.
    fn problem(&self, what: Problem) -> Answer {
        // It has no form.
        answer::problem(what, self.pages("").problem(what))
    }
}

/// The form in `request`, `None` if it is not on a page that the home has sent
/// to the browser with one of these `cookies`.
async fn form(request: Request<Incoming>, cookies: &[Cookie]) -> Option<Form> {
    let form = Form::read(request).await?;
    let token = form.field(field::TOKEN)?;
    let is_ours = cookies.iter().any(|cookie| cookie.is_token(token));
    is_ours.then_some(form)
}

/// Whether there is a page at `path` that somebody can come back to from a
/// form.
fn has_forms(path: &str) -> bool {
    [serving::SIGN_IN, serving::SIGN_OUT, serving::NEW_DEVICES].contains(&path)
        || Address::of(path).is_some()
        || serving::list_of(path).is_some()
}

/// Whether a browser with these `headers` will show the answer. It asks for a
/// page then, and for the script of one it asks for anything (WHATWG Fetch,
/// "fetching", `Accept`).
fn is_for_a_page(headers: &HeaderMap) -> bool {
    let mut accepted = headers.get_all(ACCEPT).iter();
    accepted.any(|types| {
        types
            .to_str()
            .is_ok_and(|types| types.contains("text/html"))
    })
}

/// The home that `request` is for, as the browser names it. Every request has
/// to say that once (RFC 9112, section 3.2).
fn host<B>(request: &Request<B>) -> Option<&str> {
    let mut hosts = request.headers().get_all(HOST).iter();
    let host = hosts.next()?.to_str().ok()?;
    hosts.next().is_none().then_some(host)
}

/// Where a device finds the hub, when somebody has the page open at `host`: at
/// `known`, as the log says, perhaps with a port. The reader can have come
/// through a tunnel, or to another address than the one that is for devices.
///
/// A hub that does not know its address has only a name there, which a device may
/// not know. Then it is the address of the reader, if that is one in the network.
fn found_at(host: &str, known: &str) -> String {
    if known.parse::<IpAddr>().is_ok() || known.parse::<SocketAddr>().is_ok() {
        return known.to_owned();
    }
    let port = known.rsplit_once(':');
    let port = port.and_then(|(_, port)| port.parse().ok());
    let address = host.parse().map(|host: SocketAddr| host.ip());
    let address = address.or_else(|_| host.trim_matches(['[', ']']).parse());
    match address {
        Ok(address) if !address.is_loopback() && !address.is_unspecified() => port.map_or_else(
            || address.to_string(),
            |port| SocketAddr::new(address, port).to_string(),
        ),
        _ => known.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Reader, found_at};
    use crate::testing::{Hub, TestResult};
    use cave_home_portal::label::Lang;
    use cave_home_portal::serving::Address;
    use hyper::StatusCode;
    use std::collections::BTreeMap;
    use std::thread;
    use std::time::{Duration, UNIX_EPOCH};
    use tokio::runtime::Handle;
    use tokio::time::advance;

    /// The page has no line of its own for a port that a device does not take by
    /// itself.
    #[test]
    fn a_port_for_the_devices_stays_with_the_address() {
        for (host, known, expected) in [
            ("192.0.2.50:8123", "192.0.2.7:1884", "192.0.2.7:1884"),
            ("[2001:db8::5]:8123", "192.0.2.7:1884", "192.0.2.7:1884"),
            ("[2001:db8::5]", "[2001:db8::7]:1884", "[2001:db8::7]:1884"),
            ("192.0.2.50:8123", "2001:db8::7", "2001:db8::7"),
            ("hub:8123", "192.0.2.7:1884", "192.0.2.7:1884"),
            // The hub does not know its address.
            ("192.0.2.50:8123", "raspberrypi", "192.0.2.50"),
            ("192.0.2.50:8123", "raspberrypi:1884", "192.0.2.50:1884"),
            (
                "[2001:db8::5]:8123",
                "raspberrypi:1884",
                "[2001:db8::5]:1884",
            ),
            ("localhost:8123", "raspberrypi:1884", "raspberrypi:1884"),
        ] {
            assert_eq!(found_at(host, known), expected);
        }
    }

    /// Somebody signs in anew at the very moment at which another page of the
    /// same browser opens its stream.
    #[tokio::test(start_paused = true)]
    async fn a_session_that_ends_while_a_stream_is_opened_has_none() -> TestResult {
        let hub = Hub::new()?;
        let site = &hub.show.site;
        let cookies = vec![hub.signed_in()?];
        let today = UNIX_EPOCH + Duration::from_secs(20_000 * 24 * 60 * 60);
        let used = || site.sessions.to_keep(&[], today);
        advance(Duration::from_secs(60)).await;
        let before = used();
        let id = *before.keys().next().ok_or("nobody is signed in")?;
        let runtime = Handle::current();
        let answer = thread::scope(|threads| {
            let held = site.streams.hold();
            let page = threads.spawn(|| {
                let _runtime = runtime.enter();
                let reader = Reader {
                    lang: Lang::En,
                    theme: site.theme(Lang::En),
                    way: super::Way::Plain,
                    cookies,
                    message: None,
                    sees_the_answer: false,
                };
                site.events(reader, Address::Home, false).status()
            });
            // It is waiting for the stream once it has used its session.
            while used() == before {
                thread::yield_now();
            }
            site.sessions.end(id);
            drop(held);
            page.join()
        });
        assert_eq!(answer.map_err(|_| "a panic")?, StatusCode::SEE_OTHER);
        assert_eq!(site.streams.sessions(), []);
        assert_eq!(used(), BTreeMap::new());
        Ok(())
    }
}
