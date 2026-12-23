// SPDX-License-Identifier: Apache-2.0
//! Reading messages, as they come and those from before
//! (<https://docs.ntfy.sh/subscribe/api/>).

use super::connection::Seat;
use super::params::Params;
use super::refusal::Refusal;
use super::reply::{Reply, empty, good};
use super::sign_in::Caller;
use super::{Server, full};
use crate::runtime::board::Since;
use crate::runtime::message::{Event, Message};
use crate::runtime::post::Listener;
use crate::runtime::{now, secrets, settings, times};
use futures_util::{SinkExt, StreamExt, stream};
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Bytes, Frame};
use hyper::header::{self, HeaderValue};
use hyper::http::request::Parts;
use hyper::upgrade::OnUpgrade;
use hyper::{Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, Interval, MissedTickBehavior, interval_at};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{self, Message as Said};

/// The longest thing a device can say over a WebSocket. It has nothing to say.
const LONGEST_WORD: usize = 4096;

/// Where a connection that becomes a WebSocket goes.
pub type Sockets = mpsc::Sender<Socket>;

/// A connection that becomes a WebSocket, and what is read over it.
pub struct Socket {
    upgrade: OnUpgrade,
    stream: Stream,
}

/// The form in which messages are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Json,
    Events,
    Raw,
    WebSocket,
}

impl Form {
    pub fn of(name: &str) -> Option<Self> {
        match name {
            "json" => Some(Self::Json),
            "sse" => Some(Self::Events),
            "raw" => Some(Self::Raw),
            "ws" => Some(Self::WebSocket),
            _ => None,
        }
    }

    const fn kind(self) -> &'static str {
        match self {
            Self::Json | Self::WebSocket => "application/x-ndjson; charset=utf-8",
            Self::Events => "text/event-stream; charset=utf-8",
            Self::Raw => "text/plain; charset=utf-8",
        }
    }

    fn write(self, message: &Message) -> String {
        let json = || serde_json::to_string(message).unwrap_or_default();
        match self {
            Self::Json | Self::WebSocket => json() + "\n",
            Self::Events if message.event.is_about_message() => format!("data: {}\n\n", json()),
            Self::Events => {
                let event = match message.event {
                    Event::Open => "open",
                    Event::Keepalive => "keepalive",
                    _ => "poll_request",
                };
                format!("event: {event}\ndata: {}\n\n", json())
            }
            Self::Raw if message.event == Event::Message => {
                let text = message.message.as_deref().unwrap_or_default();
                text.replace(['\r', '\n'], " ") + "\n"
            }
            Self::Raw => "\n".to_owned(),
        }
    }
}

/// What somebody wants to see of the messages.
#[derive(Debug, Default)]
struct Filter {
    id: Option<String>,
    message: Option<String>,
    title: Option<String>,
    priorities: Vec<u8>,
    tags: Vec<String>,
}

impl Filter {
    fn of(params: &Params<'_>) -> Result<Self, Refusal> {
        let priorities = params.list(&["x-priority", "priority", "prio", "p"]);
        let priorities = priorities.iter().map(|text| {
            let priority = settings::priority(text).map(crate::Priority::level);
            priority.ok_or_else(|| Refusal::bad(40007, "the priority is 1 to 5, or its name"))
        });
        Ok(Self {
            id: params.get(&["x-id", "id"]),
            message: params.get(&["x-message", "message", "m"]),
            title: params.get(&["x-title", "title", "t"]),
            priorities: priorities.collect::<Result<_, _>>()?,
            tags: params.list(&["x-tags", "tags", "tag", "ta"]),
        })
    }

    fn lets_through(&self, message: &Message) -> bool {
        let is = |wanted: &Option<String>, given: Option<&str>| {
            wanted.as_deref().is_none_or(|wanted| given == Some(wanted))
        };
        !message.event.is_about_message()
            || is(&self.id, Some(&message.id))
                && is(&self.message, message.message.as_deref())
                && is(&self.title, message.title.as_deref())
                && (self.priorities.is_empty()
                    || self.priorities.contains(&message.priority.unwrap_or(3)))
                && self.tags.iter().all(|tag| message.tags.contains(tag))
    }
}

/// From where on somebody wants the messages.
fn since(params: &Params<'_>, poll: bool) -> Result<Since, Refusal> {
    let Some(text) = params.get(&["x-since", "since", "si"]) else {
        return Ok(if poll { Since::All } else { Since::Nothing });
    };
    Ok(match text.as_str() {
        "all" => Since::All,
        "none" => Since::Nothing,
        "latest" => Since::Latest,
        id if secrets::is_id(id) => Since::Id(text),
        other => {
            let time = other.parse().ok();
            let time = time.or_else(|| Some(now().saturating_sub(times::length(other)?)));
            time.map(Since::Time)
                .ok_or_else(|| Refusal::bad(40008, "since when is `10m`, a time, or an id"))?
        }
    })
}

/// What one device hears.
struct Stream {
    server: Arc<Server>,
    /// The topics as one text.
    topics: String,
    caller: Caller,
    filter: Filter,
    /// What is there already.
    before: VecDeque<Arc<Message>>,
    /// `None` for somebody who wants only that.
    listener: Option<Listener>,
    keepalive: Interval,
    closing: watch::Receiver<bool>,
    _seat: Option<Seat<String>>,
}

impl Stream {
    /// The next thing to say, or `None` at the end. It can be given up where
    /// it is and asked for again.
    async fn next(&mut self) -> Option<Arc<Message>> {
        loop {
            let next = if let Some(message) = self.before.pop_front() {
                message
            } else {
                let listener = self.listener.as_mut()?;
                tokio::select! {
                    biased;
                    _ = self.closing.wait_for(|closing| *closing) => return None,
                    message = listener.next() => message?,
                    _ = self.keepalive.tick() => word(Event::Keepalive, &self.topics),
                }
            };
            // Whoever had the sign-in may not be the one who has it now.
            if let Caller::Account { name, changes } = &self.caller {
                if self.server.accounts.changes(name) != *changes {
                    return None;
                }
            }
            if self.filter.lets_through(&next) {
                return Some(next);
            }
        }
    }
}

/// A word about the stream itself.
fn word(event: Event, topics: &str) -> Arc<Message> {
    // Without randomness it is a word all the same: nobody asks for its id.
    let id = secrets::id().unwrap_or_default();
    Arc::new(Message::new(id, event, topics, now()))
}

impl Server {
    pub(super) fn listen(
        self: &Arc<Self>,
        request: &mut Parts,
        topics: Vec<String>,
        form: Form,
        caller: Caller,
        sockets: Sockets,
    ) -> Result<Reply, Refusal> {
        let key = match form {
            Form::WebSocket => Some(websocket_key(request)?),
            _ => None,
        };
        let params = Params::of(request);
        let poll = params.is(&["x-poll", "poll", "po"], false);
        let scheduled = params.is(&["x-scheduled", "scheduled", "sched"], false);
        let since = since(&params, poll)?;
        let filter = Filter::of(&params)?;
        let seat = if poll {
            None
        } else {
            let seat = self.streams.take(caller.key());
            let text = "too many streams at the same time";
            Some(seat.ok_or_else(|| Refusal::too_many(42903, text, None))?)
        };
        let (before, listener) = self.post.listen(&topics, &since, scheduled);
        let mut before = VecDeque::from(before);
        let topics = topics.join(",");
        if !poll {
            before.push_front(word(Event::Open, &topics));
        }
        let pause = self.limits.keepalive;
        let mut keepalive = interval_at(Instant::now() + pause, pause);
        keepalive.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut stream = Stream {
            server: self.clone(),
            topics,
            caller,
            filter,
            before,
            listener: (!poll).then_some(listener),
            keepalive,
            closing: self.closing.clone(),
            _seat: seat,
        };
        if let Some(key) = key {
            let upgrade = request.extensions.remove::<OnUpgrade>();
            let upgrade = upgrade.ok_or_else(Refusal::broken)?;
            sockets
                .try_send(Socket { upgrade, stream })
                .map_err(|_| Refusal::broken())?;
            return Ok(switching(&key));
        }
        if poll {
            let mut text = String::new();
            for message in std::mem::take(&mut stream.before) {
                if stream.filter.lets_through(&message) {
                    text.push_str(&form.write(&message));
                }
            }
            return Ok(good(form.kind(), full(text)));
        }
        let lines = stream::unfold(stream, move |mut stream| async move {
            let message = stream.next().await?;
            let line = Bytes::from(form.write(&message));
            Some((Ok::<_, Infallible>(Frame::data(line)), stream))
        });
        Ok(good(form.kind(), StreamBody::new(lines).boxed_unsync()))
    }
}

/// What the answer to a request for a WebSocket is made of.
fn websocket_key(request: &Parts) -> Result<String, Refusal> {
    let says = |name, word: &str| {
        let value = request.headers.get(name).and_then(|it| it.to_str().ok());
        value.is_some_and(|value| {
            let mut words = value.split(',');
            words.any(|given| given.trim().eq_ignore_ascii_case(word))
        })
    };
    let key = request.headers.get(header::SEC_WEBSOCKET_KEY);
    let is_one = says(header::UPGRADE, "websocket")
        && says(header::CONNECTION, "upgrade")
        && says(header::SEC_WEBSOCKET_VERSION, "13");
    match key {
        Some(key) if is_one => Ok(derive_accept_key(key.as_bytes())),
        _ => Err(Refusal::bad(40016, "here is a WebSocket, and nothing else")),
    }
}

/// The answer after which the connection is a WebSocket.
fn switching(key: &str) -> Reply {
    let mut reply = Response::new(empty());
    *reply.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let headers = reply.headers_mut();
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    if let Ok(key) = HeaderValue::from_str(key) {
        headers.insert(header::SEC_WEBSOCKET_ACCEPT, key);
    }
    reply
}

/// Say everything over a WebSocket, until one of the two hangs up.
pub async fn over_websocket(socket: Socket) {
    let Socket {
        upgrade,
        mut stream,
    } = socket;
    let Ok(upgraded) = upgrade.await else {
        return;
    };
    let config = WebSocketConfig {
        max_message_size: Some(LONGEST_WORD),
        max_frame_size: Some(LONGEST_WORD),
        ..WebSocketConfig::default()
    };
    let io = TokioIo::new(upgraded);
    let mut socket = WebSocketStream::from_raw_socket(io, Role::Server, Some(config)).await;
    let _ = say(&mut stream, &mut socket).await;
    let _ = socket.close(None).await;
}

type Upgraded = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;

async fn say(stream: &mut Stream, socket: &mut Upgraded) -> Result<(), tungstenite::Error> {
    // Whether the device has said something since the last ping.
    let mut is_there = true;
    loop {
        tokio::select! {
            message = stream.next() => match message {
                None => return Ok(()),
                Some(message) if message.event == Event::Keepalive => {
                    if !std::mem::take(&mut is_there) {
                        return Ok(());
                    }
                    socket.send(Said::Ping(Vec::new())).await?;
                }
                Some(message) => {
                    let line = Form::WebSocket.write(&message);
                    socket.send(Said::Text(line.trim_end().to_owned())).await?;
                }
            },
            said = socket.next() => match said {
                // Answering a ping is done where it is read.
                Some(Ok(said)) if !said.is_close() => is_there = true,
                _ => return Ok(()),
            },
        }
    }
}
