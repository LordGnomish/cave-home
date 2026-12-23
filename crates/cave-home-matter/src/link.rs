// SPDX-License-Identifier: Apache-2.0
//! Talking with devices over UDP (Matter core specification, 4.4 to 4.12).
//!
//! A [`Link`] is one socket for all devices. On it run sessions, each with one
//! device and sealed with its keys, and in each session exchanges: a question,
//! its answer, and what may follow from that. UDP loses messages, repeats them
//! and turns their order around. Whoever uses an [`Exchange`] sees nothing of
//! that: [`Exchange::send`] sends a message again until the other side says
//! that it has it, and each message comes out of [`Exchange::receive`] once.

use crate::crypto::random;
use crate::error::{MatterError, Result};
use crate::message::{Header, LONGEST, Payload, Window, open_message, seal_message};
use crate::session::{SessionKeys, Timing};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

/// The protocol that sessions are made and ended with.
pub const SECURE_CHANNEL: u16 = 0;
/// A message that says only that another one has arrived.
const STANDALONE_ACK: u8 = 0x10;
/// How a conversation has ended.
pub const STATUS_REPORT: u8 = 0x40;
/// The status report of whoever ends a session (4.11.1.4).
const CLOSE_SESSION: [u8; 8] = [0, 0, 0, 0, 0, 0, 3, 0];

/// How often a message is sent before the other side counts as away (4.12.8).
const MOST_TRANSMISSIONS: u32 = 5;
/// How long a message waits for an answer that can say that it has arrived
/// (`MRP_STANDALONE_ACK_TIMEOUT`).
const ACK_DELAY: Duration = Duration::from_millis(200);

/// How many conversations that others have begun wait to be looked at, and how
/// many messages in each. What does not fit is sent again.
const WAITING_CALLS: usize = 64;
const WAITING_MESSAGES: usize = 8;

/// How long a conversation without a session is remembered after its end: the
/// other side may not have heard yet that its last message has arrived.
const REMEMBERED: Duration = Duration::from_secs(20);

/// How many conversations without a session others can have with us at a time.
/// Everybody in the network can begin one.
const MOST_STRANGERS: usize = 32;

/// How a conversation finds its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    /// None yet. It goes by a number that whoever called has thought of.
    Open { is_ours: bool, caller: u64 },
    /// The session with this number of ours.
    Session(u16),
}

/// How a message finds its conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    place: Place,
    exchange: u16,
    is_ours: bool,
}

/// A conversation as the link sees it.
struct Talk {
    inbox: mpsc::Sender<Payload>,
    /// The message that is being sent, and whom to tell that it has arrived.
    sending: Option<(u32, oneshot::Sender<()>)>,
    /// A message of the other side it does not know yet that we have.
    owes: Option<u32>,
}

/// A session, or what stands in for one before there is any.
struct Side {
    address: SocketAddr,
    timing: Timing,
    seen: Window,
    last_heard: Option<Instant>,
    /// `None` before there is a session.
    secure: Option<Secure>,
    /// When the last conversation without a session has ended.
    ended: Option<Instant>,
}

struct Secure {
    peer_session: u16,
    /// For what we send, and for what we hear.
    send_key: [u8; 16],
    hear_key: [u8; 16],
    challenge: [u8; 16],
    own_node: u64,
    peer_node: u64,
    /// The number of the next message.
    counter: u32,
    /// Where conversations go that the other side begins.
    calls: mpsc::Sender<Exchange>,
}

#[derive(Default)]
struct State {
    sides: HashMap<Place, Side>,
    talks: HashMap<Key, Talk>,
    /// The numbers of sessions that are being made.
    reserved: Vec<u16>,
    /// The number of the next message without a session.
    counter: u32,
    next_exchange: u16,
}

struct Inner {
    socket: UdpSocket,
    /// Whether the socket speaks IPv6, and IPv4 in the clothes of it.
    is_v6: bool,
    state: Mutex<State>,
    calls: mpsc::Sender<Exchange>,
    /// What says only that something has arrived, for the task that listens:
    /// whoever has it to say has no time to wait for the network.
    acks: mpsc::UnboundedSender<Message>,
}

/// Bytes, and where they go.
type Message = (Vec<u8>, SocketAddr);

/// A new conversation, and the room for it.
type Called = (mpsc::OwnedPermit<Exchange>, Exchange);

/// When to say that a message has arrived.
enum Ack {
    Now(Option<Message>),
    /// An answer may say so by the way.
    Later,
}

/// A socket for all devices. A clone is the same one. It listens until the last
/// clone is gone, and everything that was made with it.
#[derive(Clone)]
pub struct Link {
    inner: Arc<Inner>,
    _listening: Arc<Listening>,
}

/// The task that listens. It ends with the link.
struct Listening(JoinHandle<()>);

impl Drop for Listening {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Link").finish_non_exhaustive()
    }
}

impl Payload {
    const fn is_standalone_ack(&self) -> bool {
        self.protocol == SECURE_CHANNEL && self.opcode == STANDALONE_ACK
    }
}

/// Everything about a new session that is not known by its keys.
#[derive(Debug, Clone)]
pub struct NewSession {
    pub keys: SessionKeys,
    /// Whether we have called.
    pub is_initiator: bool,
    pub peer_session: u16,
    /// Which member we are, 0 before the device is one.
    pub own_node: u64,
    pub peer_node: u64,
    pub address: SocketAddr,
    pub timing: Timing,
}

/// A number of ours for a session that is being made.
pub struct Reserved {
    link: Link,
    id: u16,
}

impl Reserved {
    #[must_use]
    pub const fn id(&self) -> u16 {
        self.id
    }

    /// The session is there. What the other side begins in it comes out where
    /// everything does that nobody has asked for.
    #[must_use]
    pub fn begin(self, new: NewSession) -> Session {
        let calls = self.link.inner.calls.clone();
        self.begin_with(new, calls)
    }

    /// The session is there, and what the other side begins in it goes to
    /// `calls`.
    #[must_use]
    pub fn begin_with(self, new: NewSession, calls: mpsc::Sender<Exchange>) -> Session {
        let NewSession { keys, .. } = new;
        let (send_key, hear_key) = if new.is_initiator {
            (keys.i2r_key, keys.r2i_key)
        } else {
            (keys.r2i_key, keys.i2r_key)
        };
        let side = Side {
            address: new.address,
            timing: new.timing,
            seen: Window::default(),
            last_heard: Some(Instant::now()),
            secure: Some(Secure {
                peer_session: new.peer_session,
                send_key,
                hear_key,
                challenge: keys.attestation_challenge,
                own_node: new.own_node,
                peer_node: new.peer_node,
                counter: first_counter(),
                calls,
            }),
            ended: None,
        };
        let place = Place::Session(self.id);
        self.link.inner.state.lock().sides.insert(place, side);
        Session {
            link: self.link.clone(),
            id: self.id,
        }
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        let mut state = self.link.inner.state.lock();
        state.reserved.retain(|id| *id != self.id);
    }
}

/// Where a count of messages begins: anywhere in its first part, so that it
/// says nothing about how long somebody has been there (4.6.1.1).
fn first_counter() -> u32 {
    u32::from_le_bytes(random()) >> 4 | 1
}

impl Link {
    /// Listen on a free port of all networks of this computer. What others
    /// begin comes out of the receiver.
    ///
    /// # Errors
    /// There is no network.
    pub async fn everywhere() -> Result<(Self, mpsc::Receiver<Exchange>)> {
        let any = |ip: IpAddr| Self::open(SocketAddr::new(ip, 0));
        match any(Ipv6Addr::UNSPECIFIED.into()).await {
            // A computer without IPv6 still finds the devices that have both.
            Err(_) => any(Ipv4Addr::UNSPECIFIED.into()).await,
            link => link,
        }
    }

    /// Listen on `address`. What others begin comes out of the receiver.
    ///
    /// # Errors
    /// The address cannot be used.
    pub async fn open(address: SocketAddr) -> Result<(Self, mpsc::Receiver<Exchange>)> {
        let socket = UdpSocket::bind(address)
            .await
            .map_err(|error| MatterError::Transport(error.to_string()))?;
        let (calls, called) = mpsc::channel(WAITING_CALLS);
        let (acks, waiting) = mpsc::unbounded_channel();
        let state = State {
            counter: first_counter(),
            next_exchange: u16::from_le_bytes(random()),
            ..State::default()
        };
        let is_v6 = socket.local_addr().is_ok_and(|address| address.is_ipv6());
        let inner = Arc::new(Inner {
            socket,
            is_v6,
            state: Mutex::new(state),
            calls,
            acks,
        });
        let listening = tokio::spawn(listen(inner.clone(), waiting));
        let link = Self {
            inner,
            _listening: Arc::new(Listening(listening)),
        };
        Ok((link, called))
    }

    /// Where this link listens.
    ///
    /// # Errors
    /// The socket does not say.
    pub fn address(&self) -> Result<SocketAddr> {
        self.inner
            .socket
            .local_addr()
            .map_err(|error| MatterError::Transport(error.to_string()))
    }

    /// A number for a session that is about to be made.
    ///
    /// # Errors
    /// All of them are taken.
    pub fn reserve(&self) -> Result<Reserved> {
        let start = u16::from_le_bytes(random());
        let mut state = self.inner.state.lock();
        let id = (0..=u16::MAX)
            .map(|step| start.wrapping_add(step))
            .find(|id| {
                let place = Place::Session(*id);
                *id != 0 && !state.reserved.contains(id) && !state.sides.contains_key(&place)
            })
            .ok_or_else(|| MatterError::Internal("there are too many sessions".into()))?;
        state.reserved.push(id);
        drop(state);
        Ok(Reserved {
            link: self.clone(),
            id,
        })
    }

    /// Begin a conversation with somebody we have no session with.
    #[must_use]
    pub fn call(&self, address: SocketAddr, timing: Timing) -> Exchange {
        // The numbers for nobody's use begin with zeros (2.5.5.1).
        let caller = u64::from_le_bytes(random()) >> 1 | 1;
        let place = Place::Open {
            is_ours: true,
            caller,
        };
        let mut state = self.inner.state.lock();
        state.sides.insert(place, Side::open(address, timing));
        let exchange = Exchange::begin(&self.inner, &mut state, place);
        drop(state);
        exchange
    }
}

impl Side {
    const fn open(address: SocketAddr, timing: Timing) -> Self {
        Self {
            address,
            timing,
            seen: Window::open(),
            last_heard: None,
            secure: None,
            ended: None,
        }
    }

    /// How long to wait before a message is sent once more, which was sent
    /// `sent` times (4.12.2.1).
    fn patience(&self, sent: u32) -> Duration {
        let is_awake = self
            .last_heard
            .is_some_and(|heard| heard.elapsed() < self.timing.threshold());
        let base = if is_awake {
            self.timing.active_ms
        } else {
            self.timing.idle_ms
        };
        let steps = i32::try_from(sent.saturating_sub(2)).unwrap_or(0);
        // Up to a quarter more, so that not everybody calls at the same time.
        let [chance] = random();
        let factor = 1.1 * 1.6_f64.powi(steps) * f64::from(chance).mul_add(0.25 / 255.0, 1.0);
        Duration::from_millis(u64::from(base)).mul_f64(factor)
    }
}

impl State {
    /// The bytes of the message `payload`, and the number it has.
    fn seal(&mut self, place: Place, payload: &Payload) -> Result<(Vec<u8>, u32)> {
        let side = self.sides.get_mut(&place).ok_or_else(closed)?;
        let Some(secure) = &mut side.secure else {
            let Place::Open { is_ours, caller } = place else {
                return Err(closed());
            };
            let counter = self.counter;
            self.counter = counter.wrapping_add(1);
            let header = Header {
                session: 0,
                counter,
                source: is_ours.then_some(caller),
                destination: (!is_ours).then_some(caller),
            };
            let mut bytes = header.to_bytes();
            bytes.extend(payload.to_bytes());
            return Ok((bytes, counter));
        };
        let counter = secure.counter;
        // A number is never used twice with one key. Four billion messages take
        // years, and then a new session does (4.6.1.2).
        secure.counter = counter.checked_add(1).ok_or_else(closed)?;
        let header = Header {
            session: secure.peer_session,
            counter,
            source: None,
            destination: None,
        };
        let bytes = seal_message(&header, payload, &secure.send_key, secure.own_node)?;
        Ok((bytes, counter))
    }

    /// The message that says only that `counter` has arrived.
    fn ack(&mut self, key: Key, counter: u32) -> Option<Message> {
        let payload = Payload {
            from_initiator: key.is_ours,
            wants_ack: false,
            ack: Some(counter),
            opcode: STANDALONE_ACK,
            exchange: key.exchange,
            protocol: SECURE_CHANNEL,
            body: Vec::new(),
        };
        let (bytes, _) = self.seal(key.place, &payload).ok()?;
        Some((bytes, self.sides.get(&key.place)?.address))
    }

    /// Forget a session and everything in it.
    ///
    /// What is returned is to be dropped when nobody holds the state any more:
    /// a conversation that is still in it looks at the state when it ends.
    #[must_use]
    fn close(&mut self, place: Place) -> Option<Side> {
        self.talks.retain(|key, _| key.place != place);
        self.sides.remove(&place)
    }

    /// Forget those without a session whose conversation has ended some time
    /// ago.
    fn tidy(&mut self) {
        let talks = &self.talks;
        self.sides.retain(|place, side| {
            let is_over = side.ended.is_some_and(|at| at.elapsed() > REMEMBERED);
            !is_over || talks.keys().any(|key| key.place == *place)
        });
    }
}

fn closed() -> MatterError {
    MatterError::IncorrectState("the session has ended".into())
}

/// A session with one device. A clone is the same one. It stays until one side
/// ends it, also when nobody holds this.
#[derive(Clone)]
pub struct Session {
    link: Link,
    id: u16,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Session").field(&self.id).finish()
    }
}

impl Session {
    /// Our number for it.
    #[must_use]
    pub const fn id(&self) -> u16 {
        self.id
    }

    fn with<T>(&self, look: impl FnOnce(&mut Side) -> Option<T>) -> Option<T> {
        let place = Place::Session(self.id);
        look(self.link.inner.state.lock().sides.get_mut(&place)?)
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.with(|_| Some(())).is_some()
    }

    /// Where the device is reached now.
    #[must_use]
    pub fn address(&self) -> Option<SocketAddr> {
        self.with(|side| Some(side.address))
    }

    /// The device is reached somewhere else from now on.
    pub fn moves_to(&self, address: SocketAddr) {
        self.with(|side| {
            side.address = address;
            Some(())
        });
    }

    /// Where we listen.
    ///
    /// # Errors
    /// The socket does not say.
    pub fn link_address(&self) -> Result<SocketAddr> {
        self.link.address()
    }

    /// What shows that an answer about a certificate belongs to this session.
    #[must_use]
    pub fn challenge(&self) -> Option<[u8; 16]> {
        self.with(|side| Some(side.secure.as_ref()?.challenge))
    }

    /// Begin a conversation.
    ///
    /// # Errors
    /// The session has ended.
    pub fn exchange(&self) -> Result<Exchange> {
        let place = Place::Session(self.id);
        let mut state = self.link.inner.state.lock();
        if !state.sides.contains_key(&place) {
            return Err(closed());
        }
        let exchange = Exchange::begin(&self.link.inner, &mut state, place);
        drop(state);
        Ok(exchange)
    }

    /// End the session, and tell the device if it is there.
    pub async fn close(&self) {
        let (goodbye, side) = self.link.inner.state.lock().end(self.id);
        drop(side);
        if let Some((bytes, address)) = goodbye {
            // One that is lost is made up for: the device notices by itself
            // that nobody answers any more.
            let _ = self.link.inner.send(&bytes, address).await;
        }
    }

    /// Have it end when what is returned goes before somebody says that the
    /// session stays: whoever makes one may stop in the middle.
    #[must_use]
    pub(crate) const fn unless_kept(self) -> Unfinished {
        Unfinished(Some(self))
    }
}

/// A session that ends with this.
pub struct Unfinished(Option<Session>);

impl Unfinished {
    pub(crate) fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(session) = self.0.take() {
            let (goodbye, side) = session.link.inner.state.lock().end(session.id);
            drop(side);
            // What says that something has arrived goes the same way.
            session.link.inner.confirm(goodbye);
        }
    }
}

impl State {
    /// End the session `id`. Returns the message that says so, and what is left
    /// of it (see [`close`](Self::close)).
    fn end(&mut self, id: u16) -> (Option<Message>, Option<Side>) {
        let place = Place::Session(id);
        let goodbye = Payload {
            from_initiator: true,
            wants_ack: false,
            ack: None,
            opcode: STATUS_REPORT,
            exchange: self.new_exchange(),
            protocol: SECURE_CHANNEL,
            body: CLOSE_SESSION.to_vec(),
        };
        let sealed = self.seal(place, &goodbye);
        let address = self.sides.get(&place).map(|side| side.address);
        let goodbye = sealed.ok().map(|(bytes, _)| bytes).zip(address);
        (goodbye, self.close(place))
    }

    /// Where the other side of `place` is, and how long to wait for it after a
    /// message was sent `sent` times.
    fn patience(&self, place: Place, sent: u32) -> Result<(SocketAddr, Duration)> {
        let side = self.sides.get(&place).ok_or_else(closed)?;
        Ok((side.address, side.patience(sent)))
    }

    /// The message that is still owed for `counter`, if nothing has said in the
    /// meantime that it has arrived.
    fn owed(&mut self, key: Key, counter: u32) -> Option<Message> {
        let talk = self.talks.get_mut(&key)?;
        let owed = talk.owes.take_if(|owed| *owed == counter)?;
        self.ack(key, owed)
    }

    const fn new_exchange(&mut self) -> u16 {
        self.next_exchange = self.next_exchange.wrapping_add(1);
        self.next_exchange
    }
}

/// One conversation. It ends when this is dropped.
pub struct Exchange {
    link: Arc<Inner>,
    key: Key,
    inbox: mpsc::Receiver<Payload>,
}

impl fmt::Debug for Exchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Exchange").field(&self.key).finish()
    }
}

impl Exchange {
    /// Begin one of ours at `place`.
    fn begin(link: &Arc<Inner>, state: &mut State, place: Place) -> Self {
        let key = Key {
            place,
            exchange: state.new_exchange(),
            is_ours: true,
        };
        Self::open(link, state, key)
    }

    fn open(link: &Arc<Inner>, state: &mut State, key: Key) -> Self {
        let (inbox, messages) = mpsc::channel(WAITING_MESSAGES);
        let talk = Talk {
            inbox,
            sending: None,
            owes: None,
        };
        state.talks.insert(key, talk);
        Self {
            link: link.clone(),
            key,
            inbox: messages,
        }
    }

    /// Our number for its session, `None` if there is no session yet.
    #[must_use]
    pub const fn session_id(&self) -> Option<u16> {
        match self.key.place {
            Place::Session(id) => Some(id),
            Place::Open { .. } => None,
        }
    }

    /// Where the other side is.
    #[must_use]
    pub fn address(&self) -> Option<SocketAddr> {
        let state = self.link.state.lock();
        state.sides.get(&self.key.place).map(|side| side.address)
    }

    /// Send a message, and wait until the other side says that it has it.
    ///
    /// # Errors
    /// [`MatterError::Timeout`]: it does not say so. The session has ended, or
    /// the message is too long.
    pub async fn send(&self, protocol: u16, opcode: u8, body: Vec<u8>) -> Result<()> {
        let (arrived, mut has_arrived) = oneshot::channel();
        let bytes = {
            let mut state = self.link.state.lock();
            let talk = state.talks.get_mut(&self.key).ok_or_else(closed)?;
            let payload = Payload {
                from_initiator: self.key.is_ours,
                wants_ack: true,
                ack: talk.owes.take(),
                opcode,
                exchange: self.key.exchange,
                protocol,
                body,
            };
            let (bytes, counter) = state.seal(self.key.place, &payload)?;
            if let Some(talk) = state.talks.get_mut(&self.key) {
                talk.sending = Some((counter, arrived));
            }
            drop(state);
            bytes
        };
        if bytes.len() > LONGEST {
            return Err(MatterError::InvalidMessageLength);
        }
        for sent in 1..=MOST_TRANSMISSIONS {
            let next = self.link.state.lock().patience(self.key.place, sent);
            let (address, patience) = next?;
            // An error of the network is like a message that is lost: the next
            // one may find a way.
            let _ = self.link.send(&bytes, address).await;
            match timeout(patience, &mut has_arrived).await {
                Ok(Ok(())) => return Ok(()),
                Ok(Err(_)) => return Err(closed()),
                Err(_) => {}
            }
        }
        Err(MatterError::Timeout)
    }

    /// The next message of the other side.
    ///
    /// # Errors
    /// [`MatterError::Timeout`]: there was none for so long. The session has
    /// ended.
    pub async fn receive(&mut self, patience: Duration) -> Result<Payload> {
        match timeout(patience, self.inbox.recv()).await {
            Ok(Some(message)) => Ok(message),
            Ok(None) => Err(closed()),
            Err(_) => Err(MatterError::Timeout),
        }
    }
}

/// What the other side does not know yet is said now.
impl Drop for Exchange {
    fn drop(&mut self) {
        let mut state = self.link.state.lock();
        let owes = state.talks.remove(&self.key).and_then(|talk| talk.owes);
        let ack = owes.and_then(|counter| state.ack(self.key, counter));
        if let Place::Open { .. } = self.key.place {
            if let Some(side) = state.sides.get_mut(&self.key.place) {
                side.ended = Some(Instant::now());
            }
            state.tidy();
        }
        drop(state);
        self.link.confirm(ack);
    }
}

/// Take in everything that comes, and send what `acks` brings, for ever.
async fn listen(inner: Arc<Inner>, mut acks: mpsc::UnboundedReceiver<Message>) {
    // One byte more than there may be: a longer one is noticed that way.
    let mut bytes = vec![0; LONGEST + 1];
    loop {
        tokio::select! {
            Some((ack, address)) = acks.recv() => {
                // One that is lost is asked for again.
                let _ = inner.send(&ack, address).await;
            }
            received = inner.socket.recv_from(&mut bytes) => match received {
                Ok((length, from)) => {
                    // An IPv4 address is one, also on a socket for IPv6.
                    let ip = from.ip().to_canonical();
                    let from = if ip.is_ipv4() { SocketAddr::new(ip, from.port()) } else { from };
                    if let Some(message) = bytes.get(..length).filter(|_| length <= LONGEST) {
                        // What is no message, or not for us, is nobody's concern.
                        if let Err(error) = inner.hear(message, from) {
                            tracing::trace!(target: "cave_home_matter", %from, "{error}");
                        }
                    }
                }
                // The network has said that an earlier message did not arrive.
                Err(_) => sleep(Duration::from_millis(10)).await,
            }
        }
    }
}

/// What a message is for whoever has heard it.
enum Heard {
    /// Something new, for the conversation `Key`.
    New(Key, u32, Payload),
    /// Nothing, and maybe the other side is to know that.
    Nothing(Option<Message>),
    /// The session has ended, and this is what is left of it.
    End(Option<Side>),
}

impl Inner {
    /// Send `bytes` to `address`. An error is like a message that is lost.
    async fn send(&self, bytes: &[u8], address: SocketAddr) -> std::io::Result<usize> {
        let address = match address {
            SocketAddr::V4(old) if self.is_v6 => {
                SocketAddr::new(old.ip().to_ipv6_mapped().into(), old.port())
            }
            address => address,
        };
        self.socket.send_to(bytes, address).await
    }

    fn hear(self: &Arc<Self>, bytes: &[u8], from: SocketAddr) -> Result<()> {
        // There is one task that listens, so nothing comes in between.
        let heard = self.state.lock().hear(bytes, from, &self.calls)?;
        match heard {
            Heard::New(key, counter, payload) => {
                let call = self.called(key, &payload)?;
                let ack = self.state.lock().pass_on(key, counter, payload);
                match ack {
                    Ack::Now(ack) => self.confirm(ack),
                    Ack::Later => {
                        tokio::spawn(confirm_later(self.clone(), key, counter));
                    }
                }
                if let Some((room, exchange)) = call {
                    room.send(exchange);
                }
            }
            Heard::Nothing(ack) => self.confirm(ack),
            Heard::End(side) => drop(side),
        }
        Ok(())
    }

    /// If the other side has begun a conversation with `payload`, that
    /// conversation, and where it goes.
    ///
    /// # Errors
    /// There is no room for it. Without an answer it will be sent again.
    fn called(self: &Arc<Self>, key: Key, payload: &Payload) -> Result<Option<Called>> {
        let mut state = self.state.lock();
        if state.talks.contains_key(&key) || key.is_ours || payload.is_standalone_ack() {
            return Ok(None);
        }
        let side = state.sides.get(&key.place);
        let calls = side
            .and_then(|side| side.secure.as_ref())
            .map_or(&self.calls, |secure| &secure.calls);
        let room = calls
            .clone()
            .try_reserve_owned()
            .map_err(|_| MatterError::Transport("there is too much to do".into()))?;
        let exchange = Exchange::open(self, &mut state, key);
        drop(state);
        Ok(Some((room, exchange)))
    }

    fn confirm(&self, ack: Option<Message>) {
        if let Some(ack) = ack {
            // Nobody listens any more when the link is gone.
            let _ = self.acks.send(ack);
        }
    }
}

/// Say that the message `counter` has arrived, unless an answer has said so in
/// the meantime.
async fn confirm_later(inner: Arc<Inner>, key: Key, counter: u32) {
    sleep(ACK_DELAY).await;
    let ack = inner.state.lock().owed(key, counter);
    inner.confirm(ack);
}

impl State {
    fn hear(
        &mut self,
        bytes: &[u8],
        from: SocketAddr,
        calls: &mpsc::Sender<Exchange>,
    ) -> Result<Heard> {
        let (header, rest) = Header::from_bytes(bytes)?;
        let (place, payload) = if header.session == 0 {
            let payload = Payload::from_bytes(rest)?;
            (self.stranger(&header, &payload, from)?, payload)
        } else {
            let place = Place::Session(header.session);
            let side = self.sides.get(&place).ok_or_else(closed)?;
            let secure = side.secure.as_ref().ok_or_else(closed)?;
            let head = bytes.len() - rest.len();
            let (key, sender) = (&secure.hear_key, secure.peer_node);
            (place, open_message(bytes, head, &header, key, sender)?)
        };
        let key = Key {
            place,
            exchange: payload.exchange,
            is_ours: !payload.from_initiator,
        };
        let is_goodbye = payload.protocol == SECURE_CHANNEL
            && payload.opcode == STATUS_REPORT
            && payload.body.get(..8) == Some(&CLOSE_SESSION);
        let is_new = !self.talks.contains_key(&key) && !key.is_ours;
        let side = self.sides.get_mut(&place).ok_or_else(closed)?;
        let calls = side.secure.as_ref().map_or(calls, |secure| &secure.calls);
        let needs_room = is_new && !is_goodbye && !payload.is_standalone_ack();
        // One that there is no room for has not come. It is sent again.
        if needs_room && calls.capacity() == 0 {
            return Err(MatterError::Transport("there is too much to do".into()));
        }
        if !side.seen.takes(header.counter) {
            // It has come before, so the other side does not know that we have
            // it.
            let ack = payload.wants_ack.then(|| self.ack(key, header.counter));
            return Ok(Heard::Nothing(ack.flatten()));
        }
        side.last_heard = Some(Instant::now());
        // Whoever has the key is the device, wherever it is now.
        side.address = from;
        if is_goodbye && matches!(place, Place::Session(_)) {
            return Ok(Heard::End(self.close(place)));
        }
        Ok(Heard::New(key, header.counter, payload))
    }

    /// Give a message to the conversation it belongs to.
    fn pass_on(&mut self, key: Key, counter: u32, payload: Payload) -> Ack {
        let wants_ack = payload.wants_ack;
        let Some(talk) = self.talks.get_mut(&key) else {
            // The conversation is over on our side.
            return Ack::Now(wants_ack.then(|| self.ack(key, counter)).flatten());
        };
        let is_awaited = |sent: &mut (u32, _)| payload.ack == Some(sent.0);
        if let Some((_, arrived)) = talk.sending.take_if(is_awaited) {
            let _ = arrived.send(());
        }
        if wants_ack {
            talk.owes = Some(counter);
        }
        if !payload.is_standalone_ack() {
            // Nobody sends so many without waiting for an answer.
            let _ = talk.inbox.try_send(payload);
        }
        if wants_ack {
            Ack::Later
        } else {
            Ack::Now(None)
        }
    }

    /// Where a message belongs that is in no session.
    fn stranger(&mut self, header: &Header, payload: &Payload, from: SocketAddr) -> Result<Place> {
        let unknown = || MatterError::Transport("nobody has asked for this".into());
        let (is_ours, caller) = match (header.source, header.destination) {
            (Some(caller), None) if payload.from_initiator => (false, caller),
            (None, Some(caller)) if !payload.from_initiator => (true, caller),
            _ => return Err(unknown()),
        };
        let place = Place::Open { is_ours, caller };
        if !self.sides.contains_key(&place) {
            self.tidy();
            let is_stranger = |place: &&Place| matches!(place, Place::Open { is_ours: false, .. });
            let has_room = self.sides.keys().filter(is_stranger).count() < MOST_STRANGERS;
            if is_ours || !has_room {
                return Err(unknown());
            }
            self.sides
                .insert(place, Side::open(from, Timing::default()));
        }
        Ok(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// The other side may ask again for a while whether its last message has
    /// arrived. After that there is room for somebody else.
    #[tokio::test]
    async fn a_conversation_that_is_over_is_forgotten_after_a_while() -> TestResult {
        let (link, _calls) = Link::open("127.0.0.1:0".parse()?).await?;
        let address = link.address()?;
        let long_ago = Instant::now().checked_sub(REMEMBERED + Duration::from_secs(1));
        let long_ago = long_ago.ok_or("this computer has only just started")?;
        let place = |caller| Place::Open {
            is_ours: false,
            caller,
        };
        let mut state = link.inner.state.lock();
        for (caller, ended) in [(1, Some(long_ago)), (2, Some(Instant::now())), (3, None)] {
            let side = Side {
                ended,
                ..Side::open(address, Timing::default())
            };
            state.sides.insert(place(caller), side);
        }
        state.tidy();
        let is_there = [1, 2, 3].map(|caller| state.sides.contains_key(&place(caller)));
        drop(state);
        assert_eq!(is_there, [false, true, true]);
        Ok(())
    }
}
