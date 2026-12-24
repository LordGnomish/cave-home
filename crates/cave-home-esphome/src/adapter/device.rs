// SPDX-License-Identifier: Apache-2.0
//! The task of one device: it connects, stays connected, and tries again when
//! the connection is over.

use super::channel::{Channel, Greeting};
use super::claims::{Claims, Known};
use super::entities::Identity;
use super::key::Key;
use super::line::Line;
use super::mac::MacAddress;
use super::place::Place;
use super::session::{End, Introduction, answer, begin, read};
use super::trouble::Trouble;
use super::{DeviceConfig, TARGET};
use crate::messages::{
    DisconnectRequest, FromDevice, Numbered, PingRequest, SubscribeStatesRequest,
};
use cave_home_hub::{Home, Refused};
use std::future::Future;
use std::io;
use std::net::ToSocketAddrs;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{oneshot, watch};
use tokio::time::{Instant, sleep, sleep_until, timeout};

/// How long a device may take to take a connection. It may be starting.
const CONNECT: Duration = Duration::from_secs(60);

/// How long a device that has been asked whether it is there may take to say
/// anything (`KEEP_ALIVE_TIMEOUT_RATIO`), and how long one may that wishes for
/// much quiet (`SERVER_KEEP_ALIVE_TIMEOUT_MAX`).
const NO_ANSWER: Duration = Duration::from_secs(90);
const LONGEST_NO_ANSWER: Duration = Duration::from_secs(300);

/// The pauses after the first, the second and every further attempt that has
/// failed, in seconds: 1.8 times as long each time, and one minute at most
/// (`reconnect_logic.py`).
const PAUSES: [u64; 7] = [2, 3, 6, 10, 19, 34, 60];
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// The pause after a device has said that it goes. It is still there for a
/// moment (`EXPECTED_DISCONNECT_COOLDOWN`).
const AFTER_GOODBYE: Duration = Duration::from_secs(5);

/// How long an attempt lasts, and the pause behind it, for a device that is
/// asleep. It may be awake for some seconds only, and until somebody listens
/// for the word it sends into the network then, only trying finds it.
const SLEEPER: Duration = Duration::from_secs(5);

/// How long the stop waits for a device to say goodbye.
const FAREWELL: Duration = Duration::from_secs(1);

/// The way to connect to one device.
pub trait Dial: Send + Sync {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;

    fn dial(&self) -> impl Future<Output = io::Result<Self::Stream>> + Send;
}

/// The network of the home.
pub struct Network {
    pub host: String,
    pub port: u16,
}

impl Dial for Network {
    type Stream = TcpStream;

    async fn dial(&self) -> io::Result<TcpStream> {
        let (host, port) = (self.host.clone(), self.port);
        // The system may ask the network for the address of a name, and that can
        // take its time.
        let places = move || (&*host, port).to_socket_addrs().map(Vec::from_iter);
        let places = aside(places).await??;
        let stream = TcpStream::connect(&*places).await?;
        // A command is one small packet, and somebody waits for it.
        stream.set_nodelay(true)?;
        Ok(stream)
    }
}

/// What `work` returns, on a thread of its own.
///
/// The end of the program waits for all blocking work of the runtime, because
/// some of that writes files. For an answer from the network nobody has to wait.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> io::Result<T> {
    let (tell, told) = oneshot::channel();
    std::thread::Builder::new().spawn(move || {
        // Nobody may be waiting any more.
        let _ = tell.send(work());
    })?;
    told.await.map_err(io::Error::other)
}

/// The adapter or the home has been stopped.
struct Stopped;

impl From<Refused> for Stopped {
    /// The other errors are about entities, and those are the home's.
    fn from(_: Refused) -> Self {
        Self
    }
}

pub struct Device<D> {
    config: DeviceConfig,
    dial: D,
    number: usize,
    claims: Arc<Claims>,
    line: Arc<Line>,
    place: Place,
    /// Who is there, as the config says or as the device said, perhaps before
    /// the last start.
    mac: Option<MacAddress>,
    /// Whether it sleeps most of the time.
    sleeps: bool,
    /// How many attempts in a row have failed.
    failed: usize,
    /// How many have found the device connected with another entry.
    doubled: usize,
    /// What the log has said about it since it last worked well.
    said: Vec<Trouble>,
    /// Whether the last thing the log has said is that it is missed.
    is_missed: bool,
}

impl<D: Dial> Device<D> {
    pub fn new(
        number: usize,
        config: DeviceConfig,
        dial: D,
        home: Home,
        claims: Arc<Claims>,
    ) -> Self {
        let line = Arc::new(Line::default());
        let mac = config.mac.or_else(|| claims.last(number));
        let known = mac.and_then(|mac| claims.known(mac));
        Self {
            mac,
            place: Place::new(home, line.clone(), config.locks),
            config,
            dial,
            number,
            claims,
            line,
            sleeps: known.is_some_and(|known| known.sleeps),
            failed: 0,
            doubled: 0,
            said: Vec::new(),
            is_missed: false,
        }
    }

    /// Be there for the device until `stop` resolves or the home has stopped.
    pub async fn run(mut self, mut stop: watch::Receiver<()>) {
        loop {
            let opened = tokio::select! {
                biased;
                () = stopped(&mut stop) => break,
                opened = self.open() => opened,
            };
            let (end, lasted) = match opened {
                Ok((channel, introduction)) => {
                    let began = Instant::now();
                    let stayed = self.stay(channel, introduction, &mut stop).await;
                    self.claims.let_go(self.number);
                    match stayed {
                        Ok(end) => (end, began.elapsed()),
                        Err(Stopped) => break,
                    }
                }
                Err(end) => {
                    // One that says goodbye before it has said who it is has
                    // not been there at all.
                    let end = match end {
                        End::Goodbye => Trouble::Closed.into(),
                        end @ End::Trouble(_) => end,
                    };
                    self.note(end);
                    (end, Duration::ZERO)
                }
            };
            let pause = self.pause(end, lasted);
            tokio::select! {
                biased;
                () = stopped(&mut stop) => break,
                () = sleep(pause) => {}
            }
        }
        self.line.hang_up(false);
        self.place.leave();
    }

    /// Connect, and hear who is there and what it can do.
    async fn open(&mut self) -> Result<(Channel<D::Stream>, Introduction), End> {
        let mut key = self.config.key.clone();
        let mut opened = self.connect(key.as_ref()).await;
        let other = match opened {
            Err(End::Trouble(Trouble::HasAnotherKey(mac))) => self.claims.key_of(mac),
            // Two devices have swapped their addresses before, say, and the
            // settings do not know.
            Err(End::Trouble(Trouble::WrongKey)) => {
                self.mac.and_then(|mac| self.claims.key_of(mac))
            }
            _ => None,
        };
        if let Some(other) = other.filter(|other| Some(other) != key.as_ref()) {
            // The key is in the first message, so it takes another connection.
            key = Some(other);
            opened = self.connect(key.as_ref()).await;
        }
        let (channel, introduction) = opened?;

        let info = &introduction.info;
        let mac = info.mac_address.parse().map_err(|_| Trouble::Nameless)?;
        let greeting = Greeting {
            name: Some(info.name.clone()),
            mac: Some(info.mac_address.clone()),
        };
        self.is_expected(&greeting, key.as_ref())?;
        let names = [mac, self.identity(mac).known_as];
        let sleeps = info.has_deep_sleep;
        self.claims
            .claim(self.number, names, key.as_ref(), sleeps)?;
        if self.mac.replace(mac).is_some_and(|before| before != mac) {
            // What the home wants of the one before is not for this one.
            self.line = Arc::default();
            self.place.is_for_another(self.line.clone());
        }
        let claims = self.claims.clone();
        // It writes a file, and the end of the program waits for that.
        let _ = tokio::task::spawn_blocking(move || claims.save()).await;
        Ok((channel, introduction))
    }

    /// The same with this `key`, and without looking at everything.
    async fn connect(&self, key: Option<&Key>) -> Result<(Channel<D::Stream>, Introduction), End> {
        let patience = if self.sleeps { SLEEPER } else { CONNECT };
        let stream = timeout(patience, self.dial.dial())
            .await
            .map_err(|_| Trouble::Unreachable)?
            .map_err(|_| Trouble::Unreachable)?;
        let check = |greeting: &Greeting| self.is_expected(greeting, key);
        begin(stream, key, self.config.password.as_ref(), check).await
    }

    /// The device `mac`, as the home knows it.
    fn identity(&self, mac: MacAddress) -> Identity {
        Identity {
            mac,
            known_as: self.config.stands_in_for().unwrap_or(mac),
        }
    }

    /// Whether this is the device that belongs here, as far as it has said.
    /// `key` is the one it is spoken to with.
    fn is_expected(&self, greeting: &Greeting, key: Option<&Key>) -> Result<(), Trouble> {
        let mac: Option<MacAddress> = greeting.mac.as_ref().and_then(|mac| mac.parse().ok());
        if let Some(mac) = mac {
            self.is_right(mac, key)?;
        }
        let named = greeting.name.as_ref().zip(self.config.name.as_ref());
        if named.is_some_and(|(name, expected)| name != expected) {
            return Err(Trouble::OtherName);
        }
        Ok(())
    }

    /// Whether the device `mac` belongs here.
    fn is_right(&self, mac: MacAddress, key: Option<&Key>) -> Result<(), Trouble> {
        if let Some(right) = self.config.mac.filter(|right| *right != mac) {
            // The home has known the device by the first of them all the time.
            let known_as = self.config.replaces.unwrap_or(right);
            return Err(Trouble::OtherDevice { known_as, now: mac });
        }
        if self.claims.is_for_another(self.number, mac) {
            return Err(Trouble::Elsewhere);
        }
        let known = self.claims.known(mac);
        let had_key = known.is_some_and(Known::has_key);
        // Somebody may have taken the key out of the device and the settings.
        let is_the_same = self.mac == Some(mac);
        if key.is_none() && had_key && !is_the_same {
            return Err(Trouble::KeyIsGone(mac));
        }
        match self.mac.filter(|before| *before != mac) {
            // One that was at another address of this home is no stranger. A
            // password is for one device alone, though.
            Some(before) if known.is_none() || self.config.password.is_some() => {
                return Err(Trouble::Replaced { before, now: mac });
            }
            _ => {}
        }
        // For the device that was here last, or that the settings name, the key in
        // the settings comes first: somebody may have given it a new one, and the
        // old one can still be that of another device.
        let right = self.claims.key_of(mac);
        if !is_the_same && key.is_some() && right.is_some() && right.as_ref() != key {
            return Err(Trouble::HasAnotherKey(mac));
        }
        Ok(())
    }

    /// Everything the device and the home want of each other, until the
    /// connection is over.
    async fn stay(
        &mut self,
        mut channel: Channel<D::Stream>,
        introduction: Introduction,
        stop: &mut watch::Receiver<()>,
    ) -> Result<End, Stopped> {
        self.sleeps = introduction.info.has_deep_sleep;
        let Some(mac) = self.mac else {
            return Ok(Trouble::Nameless.into());
        };
        let who = self.identity(mac);
        let pulse = Pulse::new(introduction.quiet);
        self.place.settle(&self.config.host, who, introduction)?;
        let end = tokio::select! {
            biased;
            () = stopped(stop) => Err(Stopped),
            end = self.exchange(&mut channel, pulse) => end,
        };
        let is_asleep = self.sleeps && matches!(end, Ok(End::Goodbye));
        self.line.hang_up(is_asleep);
        let Ok(end) = end else {
            // Behind half of a message nobody would understand it.
            if !channel.is_cut_off() {
                farewell(channel).await;
            }
            return Err(Stopped);
        };
        if is_asleep {
            self.place.sleeps()?;
        } else {
            self.place.goes()?;
        }
        if matches!(end, End::Trouble(trouble) if trouble.is_of_the_device()) {
            self.note(end);
        }
        Ok(end)
    }

    async fn exchange(
        &mut self,
        channel: &mut Channel<D::Stream>,
        mut pulse: Pulse,
    ) -> Result<End, Stopped> {
        let states = vec![SubscribeStatesRequest {}.body()];
        if let Err(trouble) = channel.send(states).await {
            return Ok(trouble.into());
        }
        let mut orders = self.line.connect();
        loop {
            // In this order: what somebody wants does not wait behind
            // everything the device has to say.
            let end = tokio::select! {
                biased;
                Some(order) = orders.recv() => {
                    if order.is_given_up() {
                        continue;
                    }
                    let message = match self.place.message(order.key, &order.command) {
                        Ok(message) => message,
                        Err(refusal) => {
                            order.answer(Err(refusal));
                            continue;
                        }
                    };
                    let sent = channel.send(vec![message]).await;
                    if sent.is_ok() {
                        self.place.told(order.key, &order.command)?;
                        order.answer(Ok(()));
                    }
                    sent.map_err(End::from)
                }
                () = until(self.place.next_moment()) => {
                    self.place.catch_up()?;
                    Ok(())
                }
                () = sleep_until(pulse.next()) => {
                    if pulse.is_over() {
                        Err(Trouble::Silent.into())
                    } else if pulse.asks() {
                        channel.send(vec![PingRequest {}.body()]).await.map_err(End::from)
                    } else {
                        Ok(())
                    }
                }
                frame = channel.next() => match frame.and_then(|frame| {
                    read(frame.message_type, &frame.payload)
                }) {
                    Ok(message) => {
                        pulse.beats();
                        self.is_back();
                        if let FromDevice::State(state) = message {
                            self.place.hear(state)?;
                            Ok(())
                        } else {
                            answer(channel, &message).await
                        }
                    }
                    Err(trouble) => Err(trouble.into()),
                },
            };
            if let Err(end) = end {
                return Ok(end);
            }
        }
    }

    /// How long to wait after a connection that lasted this long.
    fn pause(&mut self, end: End, lasted: Duration) -> Duration {
        if lasted >= LONGEST_PAUSE {
            self.failed = 0;
            self.doubled = 0;
            self.said.clear();
        }
        match end {
            End::Trouble(trouble) if trouble.waits_for_somebody() => LONGEST_PAUSE,
            End::Goodbye => AFTER_GOODBYE,
            End::Trouble(_) if self.sleeps => SLEEPER,
            // It worked well until now, so it may work again.
            End::Trouble(_) if lasted >= LONGEST_PAUSE => Duration::ZERO,
            End::Trouble(_) => {
                let pause = PAUSES
                    .get(self.failed)
                    .map(|pause| Duration::from_secs(*pause));
                self.failed += 1;
                pause.unwrap_or(LONGEST_PAUSE)
            }
        }
    }

    /// It says something that the home understands. Whoever was told that there
    /// is no connection hears this as well.
    fn is_back(&mut self) {
        if std::mem::take(&mut self.is_missed) {
            let host = &self.config.host;
            tracing::warn!(target: TARGET, "the device at `{host}` answers now");
        }
    }

    /// Say why there is no connection, once for each reason until it has worked
    /// well for a while. A device that is
    /// asleep is no reason.
    fn note(&mut self, end: End) {
        let End::Trouble(trouble) = end else {
            return;
        };
        let is_asleep = self.sleeps && !trouble.waits_for_somebody();
        // Two devices that swap their addresses do not leave at the same moment.
        // One is given up two minutes after the other at most.
        if trouble == Trouble::Twice {
            self.doubled += 1;
            if self.doubled < 3 {
                return;
            }
        }
        if is_asleep || self.said.contains(&trouble) {
            return;
        }
        self.said.push(trouble);
        self.is_missed = true;
        tracing::warn!(target: TARGET, "{}", trouble.sentence(&self.config.host));
    }
}

/// Resolves when the adapter is stopped or dropped.
async fn stopped(stop: &mut watch::Receiver<()>) {
    // Nothing is ever sent: the other side goes away.
    while stop.changed().await.is_ok() {}
}

/// Resolves at this moment, and never without one.
async fn until(moment: Option<Instant>) {
    match moment {
        Some(moment) => sleep_until(moment).await,
        None => std::future::pending().await,
    }
}

/// Say goodbye, so that the device has room for others at once.
async fn farewell<S: AsyncRead + AsyncWrite + Unpin>(mut channel: Channel<S>) {
    let goodbye = async {
        channel
            .send(vec![DisconnectRequest::default().body()])
            .await?;
        loop {
            let frame = channel.next().await?;
            let message = read(frame.message_type, &frame.payload)?;
            if message == FromDevice::DisconnectResponse {
                return Ok::<(), Trouble>(());
            }
        }
    };
    // It is over in any case.
    let _ = timeout(FAREWELL, goodbye).await;
}

/// Whether the device is still there (`_async_send_keep_alive`).
struct Pulse {
    /// How long there is quiet before it is asked.
    quiet: Duration,
    /// When to look again whether there was anything.
    look: Instant,
    /// Whether nothing has come since the last look.
    is_quiet: bool,
    /// When the device is given up, if it has been asked and said nothing.
    limit: Option<Instant>,
}

impl Pulse {
    fn new(quiet: Duration) -> Self {
        Self {
            quiet,
            look: Instant::now() + quiet,
            is_quiet: true,
            limit: None,
        }
    }

    /// The device has said something, whatever it was.
    const fn beats(&mut self) {
        self.is_quiet = false;
        self.limit = None;
    }

    fn next(&self) -> Instant {
        self.limit.map_or(self.look, |limit| limit.min(self.look))
    }

    fn is_over(&self) -> bool {
        self.limit.is_some_and(|limit| limit <= Instant::now())
    }

    /// Look whether it is time to ask the device.
    fn asks(&mut self) -> bool {
        let now = Instant::now();
        self.look = now + self.quiet;
        let is_quiet = std::mem::replace(&mut self.is_quiet, true);
        if is_quiet && self.limit.is_none() {
            self.limit = Some(now + (self.quiet * 3 / 2).clamp(NO_ANSWER, LONGEST_NO_ANSWER));
        }
        is_quiet
    }
}

#[cfg(test)]
mod tests;
