// SPDX-License-Identifier: Apache-2.0
//! The server for the ntfy app, over the interface that ntfy documents
//! (<https://docs.ntfy.sh/publish/>, <https://docs.ntfy.sh/subscribe/api/>).

mod connection;
mod listen;
mod params;
mod publish;
mod refusal;
mod reply;
mod sign_in;

use super::accounts::Accounts;
use super::answers;
use super::limits::Limits;
use super::pictures::{self, Pictures};
use super::post::{Audience, Post};
use crate::{Access, Lang, RateLimiter, Topic};
use connection::{Patient, Seat, Seats, device};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::http::request::Parts;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, header};
use hyper_util::rt::{TokioIo, TokioTimer};
use params::Params;
use parking_lot::Mutex;
use refusal::Refusal;
use reply::{Reply, empty, full, good, json};
use serde_json::{Value, json};
use sign_in::Caller;
use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

/// The longest line of a request with its headers together. It has to hold the
/// buttons of a message.
const LONGEST_HEAD: usize = 32 * 1024;

/// How many headers a request can have. Browsers and proxies send about
/// twenty.
const MOST_HEADERS: usize = 100;

/// How long a stop waits for those who are being answered.
const GOODBYE: Duration = Duration::from_secs(3);

/// How often there is a new request, and a new wrong sign-in.
const REQUEST_EVERY: u64 = 5;
const WRONG_SIGN_IN_EVERY: u64 = 60;

/// The page a pressed button calls.
pub const ANSWER_PATH: &str = "/v1/answer";

/// What the home does when a button has been pressed that says this. Returns
/// whether it did.
pub type Answered = Box<dyn Fn(Value) -> bool + Send + Sync>;

/// What the household has said about the server.
pub struct Wanted {
    /// Where the phones find it.
    pub address: String,
    pub access: Access,
    pub language: Lang,
}

pub struct Server {
    pub address: String,
    pub post: Arc<Post>,
    pub accounts: Arc<Accounts>,
    pub access: Access,
    pub limits: Limits,
    pub answered: Answered,
    pub pictures: Arc<Pictures>,
    pub language: Lang,
    connections: Arc<Seats<IpAddr>>,
    streams: Arc<Seats<String>>,
    requests: Mutex<RateLimiter>,
    wrong_sign_ins: Mutex<RateLimiter>,
    began: Instant,
    /// `true` when the server stops.
    closing: watch::Receiver<bool>,
}

/// What a connection is held by: the one who answers a request, and the one
/// who goes on with it as a WebSocket.
type Held = Arc<Seat<IpAddr>>;

impl Server {
    pub fn new(
        wanted: Wanted,
        post: Arc<Post>,
        accounts: Arc<Accounts>,
        limits: Limits,
        answered: Answered,
        pictures: Arc<Pictures>,
        closing: watch::Receiver<bool>,
    ) -> Self {
        Self {
            address: wanted.address,
            post,
            accounts,
            access: wanted.access,
            language: wanted.language,
            connections: Arc::new(Seats::new(limits.connections, limits.connections_of_one)),
            streams: Arc::new(Seats::new(limits.connections, limits.streams_of_one)),
            requests: Mutex::new(RateLimiter::new(limits.requests, REQUEST_EVERY)),
            wrong_sign_ins: Mutex::new(RateLimiter::new(
                limits.wrong_sign_ins,
                WRONG_SIGN_IN_EVERY,
            )),
            limits,
            answered,
            pictures,
            began: Instant::now(),
            closing,
        }
    }

    pub fn connections(&self) -> usize {
        self.connections.taken()
    }

    /// Answer whoever comes to `listener`, until the server stops.
    pub async fn run(self: Arc<Self>, listener: TcpListener) {
        let mut open = JoinSet::new();
        let mut closing = self.closing.clone();
        loop {
            let accepted = tokio::select! {
                _ = closing.wait_for(|closing| *closing) => break,
                accepted = listener.accept() => accepted,
                Some(_) = open.join_next() => continue,
            };
            match accepted {
                Ok((stream, from)) => {
                    // Without a place it is closed at once.
                    if let Some(seat) = self.connections.take(device(from.ip())) {
                        let _ = stream.set_nodelay(true);
                        let stream =
                            Patient::new(stream, self.limits.patience, self.limits.keepalive);
                        open.spawn(self.clone().talk(stream, Arc::new(seat)));
                    }
                }
                // The program has no file left for one more, say. Those who
                // are there go on, and one of them goes some time.
                Err(_) => sleep(Duration::from_millis(100)).await,
            }
        }
        drop(listener);
        let _ = timeout(GOODBYE, async { while open.join_next().await.is_some() {} }).await;
    }

    /// Everything that is said on one connection.
    async fn talk(self: Arc<Self>, stream: Patient, seat: Held) {
        let mut closing = self.closing.clone();
        let mut others = JoinSet::new();
        {
            let (sockets, mut new_sockets) = tokio::sync::mpsc::channel(1);
            let answer = |request| {
                let (server, seat, sockets) = (self.clone(), seat.clone(), sockets.clone());
                async move { Ok::<_, Infallible>(server.answer(request, &seat, sockets).await) }
            };
            let connection = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(self.limits.patience)
                .max_buf_size(LONGEST_HEAD)
                .max_headers(MOST_HEADERS)
                .serve_connection(TokioIo::new(stream), service_fn(answer))
                .with_upgrades();
            tokio::pin!(connection);
            let mut is_closing = false;
            loop {
                tokio::select! {
                    // Whatever is wrong with the connection, it has ended.
                    _ = &mut connection => break,
                    _ = closing.wait_for(|closing| *closing), if !is_closing => {
                        is_closing = true;
                        connection.as_mut().graceful_shutdown();
                    }
                }
            }
            while let Ok(socket) = new_sockets.try_recv() {
                others.spawn(listen::over_websocket(socket));
            }
        }
        while others.join_next().await.is_some() {}
        drop(seat);
    }

    /// The time for the paces, in seconds.
    fn tick(&self) -> u64 {
        self.began.elapsed().as_secs()
    }

    async fn answer(
        self: Arc<Self>,
        request: Request<Incoming>,
        seat: &Held,
        sockets: listen::Sockets,
    ) -> Reply {
        let (mut parts, body) = request.into_parts();
        let from = *seat.of();
        let done = self.route(&mut parts, body, from, sockets).await;
        done.unwrap_or_else(Refusal::reply)
    }

    async fn route(
        self: Arc<Self>,
        request: &mut Parts,
        body: Incoming,
        from: IpAddr,
        sockets: listen::Sockets,
    ) -> Result<Reply, Refusal> {
        let path = request.uri.path().to_owned();
        let path: Vec<&str> = path.split('/').skip(1).collect();
        let method = request.method.clone();
        let is_get = method == Method::GET;
        let writes = method == Method::POST || method == Method::PUT;
        match path.as_slice() {
            _ if method == Method::OPTIONS => return Ok(options()),
            ["v1", "health"] if is_get => {
                return Ok(json(&json!({ "healthy": true, "role": "active" })));
            }
            ["v1", "config"] if is_get => return Ok(self.information()),
            ["v1", "answer"] if writes => return self.press(body, from).await,
            [pictures::PATH, name] if is_get || method == Method::HEAD => {
                return self.picture(name, from);
            }
            _ => {}
        }
        let act = match path.as_slice() {
            [""] if writes => Act::PublishJson,
            [topic] if writes => Act::Publish(topic, None),
            [topic, sequence] if writes => Act::Publish(topic, Some(sequence)),
            [topic, "publish" | "send" | "trigger"] if is_get => Act::Publish(topic, None),
            [topic, sequence] if method == Method::DELETE => Act::Delete(topic, sequence),
            [topic, sequence, "delete"] if is_get => Act::Delete(topic, sequence),
            [topic, sequence, "read" | "clear"] if is_get || method == Method::PUT => {
                Act::Clear(topic, sequence)
            }
            [topics, "auth"] if is_get => Act::Check(topics),
            [topics, form] if is_get => Act::Listen(
                topics,
                listen::Form::of(form).ok_or_else(Refusal::not_found)?,
            ),
            _ => return Err(Refusal::not_found()),
        };
        act.has_names()?;
        let caller = self.sign_in(&Params::of(request), from).await?;
        self.count_request(&caller)?;
        match act {
            Act::PublishJson => self.publish_json(request, body, &caller).await,
            Act::Publish(topic, sequence) => {
                self.may_write(&caller, topic)?;
                self.publish(request, body, topic, sequence).await
            }
            Act::Delete(topic, sequence) => {
                self.may_write(&caller, topic)?;
                self.mark(topic, sequence, super::message::Event::MessageDelete)
                    .await
            }
            Act::Clear(topic, sequence) => {
                self.may_write(&caller, topic)?;
                self.mark(topic, sequence, super::message::Event::MessageClear)
                    .await
            }
            Act::Check(topics) => {
                self.may_read(&caller, topics)?;
                Ok(json(&json!({ "success": true })))
            }
            Act::Listen(topics, form) => {
                let topics = self.may_read(&caller, topics)?;
                self.listen(request, &topics, form, caller, &sockets)
            }
        }
    }

    /// One request more of `caller`.
    fn count_request(&self, caller: &Caller) -> Result<(), Refusal> {
        let (key, now) = (caller.key(), self.tick());
        let mut requests = self.requests.lock();
        if requests.known() > self.limits.connections {
            requests.forget_rested(now);
        }
        let may = requests.take(&key, now);
        let wait = requests.wait(&key, now);
        drop(requests);
        if may {
            Ok(())
        } else {
            Err(Refusal::too_many(42901, "too many requests", Some(wait)))
        }
    }

    fn may_write(&self, caller: &Caller, topic: &str) -> Result<(), Refusal> {
        is_no_page(topic)?;
        if self.access.may_write(topic, caller.account()) {
            Ok(())
        } else {
            Err(Refusal::forbidden())
        }
    }

    /// The topics in `list`, with commas between them, if `caller` may read
    /// all of them.
    fn may_read(&self, caller: &Caller, list: &str) -> Result<Vec<String>, Refusal> {
        let mut topics = Vec::new();
        if !list.split(',').all(is_name) {
            return Err(Refusal::not_found());
        }
        for topic in list.split(',') {
            is_no_page(topic)?;
            if !self.access.may_read(topic, caller.account()) {
                return Err(Refusal::forbidden());
            }
            // There are no more of them than topics in the home.
            if !topics.iter().any(|known| known == topic) {
                topics.push(topic.to_owned());
            }
        }
        Ok(topics)
    }

    /// What the server can do, for an app that asks before it shows something.
    fn information(&self) -> Reply {
        json(&json!({
            "base_url": self.address,
            "app_root": "/",
            "enable_login": true,
            "require_login": false,
            "enable_signup": false,
            "enable_payments": false,
            "enable_calls": false,
            "enable_emails": false,
            "enable_reset_password": false,
            "enable_reservations": false,
            "enable_web_push": false,
            "billing_contact": "",
            "web_push_public_key": "",
            "disallowed_topics": super::settings::PAGES,
        }))
    }

    /// The picture with this name. Whoever has the address has the message, so
    /// nobody is asked for a sign-in: the app does not send one for a file.
    fn picture(&self, name: &str, from: IpAddr) -> Result<Reply, Refusal> {
        self.count_request(&Caller::Nobody(from))?;
        let picture = self.pictures.get(name).ok_or_else(Refusal::not_found)?;
        let mut reply = good(picture.kind, full(picture.bytes));
        let headers = reply.headers_mut();
        let no_store = header::HeaderValue::from_static("no-store");
        headers.insert(header::CACHE_CONTROL, no_store);
        let nosniff = header::HeaderValue::from_static("nosniff");
        headers.insert(header::X_CONTENT_TYPE_OPTIONS, nosniff);
        Ok(reply)
    }

    /// Somebody has pressed a button of a message. What it sends is known only
    /// to those who have the message, and stands for their sign-in.
    async fn press(&self, body: Incoming, from: IpAddr) -> Result<Reply, Refusal> {
        self.may_try(from)?;
        let secret = self.read(body, 256).await?;
        let says = std::str::from_utf8(&secret).ok();
        let answer = says.and_then(|secret| self.post.answer(secret.trim()));
        let Some(answer) = answer else {
            self.count_wrong(from);
            return Err(Refusal::not_found());
        };
        if let Some(label) = &answer.asks {
            self.count_request(&Caller::Nobody(from))?;
            self.ask_again(label, answer.says).await?;
            return Ok(json(&json!({ "success": true })));
        }
        if (self.answered)(answer.says) {
            Ok(json(&json!({ "success": true })))
        } else {
            Err(Refusal::stopping())
        }
    }

    /// Ask the person who may press the button `label` whether they mean it.
    async fn ask_again(&self, label: &str, says: Value) -> Result<(), Refusal> {
        let person = says["person"].as_str().unwrap_or_default().to_owned();
        let time = self.limits.asked_again_for;
        let question = answers::question(&self.address, &person, label, says, time);
        let (message, answers) = question.map_err(|_| Refusal::broken())?;
        let asked = self.post.publish_to(Audience::PhoneOnly, message, answers);
        let asked = asked.await;
        asked.map(|_| ()).map_err(|_| Refusal::broken())
    }

    /// The body of a request, which has at most `most` bytes.
    async fn read(&self, body: Incoming, most: usize) -> Result<Bytes, Refusal> {
        match timeout(self.limits.patience, Limited::new(body, most).collect()).await {
            Ok(Ok(body)) => Ok(body.to_bytes()),
            Ok(Err(error)) if error.is::<LengthLimitError>() => Err(Refusal::too_large()),
            Ok(Err(_)) | Err(_) => Err(Refusal::too_slow()),
        }
    }
}

/// What somebody wants, and of which topics.
enum Act<'p> {
    PublishJson,
    Publish(&'p str, Option<&'p str>),
    Delete(&'p str, &'p str),
    Clear(&'p str, &'p str),
    Check(&'p str),
    Listen(&'p str, listen::Form),
}

impl Act<'_> {
    /// Topics and messages have names, or there is nothing at this address.
    fn has_names(&self) -> Result<(), Refusal> {
        let has = match self {
            // Asked with those who may.
            Self::PublishJson | Self::Check(_) | Self::Listen(..) => true,
            Self::Publish(topic, sequence) => is_name(topic) && sequence.is_none_or(is_name),
            Self::Delete(topic, sequence) | Self::Clear(topic, sequence) => {
                is_name(topic) && is_name(sequence)
            }
        };
        if has {
            Ok(())
        } else {
            Err(Refusal::not_found())
        }
    }
}

fn is_name(text: &str) -> bool {
    Topic::new(text).is_ok()
}

fn is_no_page(topic: &str) -> Result<(), Refusal> {
    if super::settings::PAGES.contains(&topic) {
        Err(Refusal::page())
    } else {
        Ok(())
    }
}

/// What a page of another server may ask for.
fn options() -> Reply {
    let mut reply = good("text/plain", empty());
    let headers = reply.headers_mut();
    headers.remove(header::CONTENT_TYPE);
    let methods = header::HeaderValue::from_static("GET, PUT, POST, DELETE");
    headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, methods);
    let any = header::HeaderValue::from_static("*, Authorization");
    headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, any);
    reply
}
