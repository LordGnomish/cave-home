// SPDX-License-Identifier: Apache-2.0
//! The task of one device: it connects, stays connected, and tries again when
//! the connection is over.

use super::channel::{Channel, Greeting};
use super::entities::Identity;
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
use parking_lot::Mutex;
use std::collections::HashMap;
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

/// How long there is quiet before a device is asked whether it is there
/// (`KEEP_ALIVE_FREQUENCY`).
const QUIET: Duration = Duration::from_secs(20);
/// How long it may take to say anything then (`KEEP_ALIVE_TIMEOUT_RATIO`).
const NO_ANSWER: Duration = Duration::from_secs(90);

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

/// Which task a device belongs to.
#[derive(Default)]
pub struct Claims {
    /// The devices that the settings name, by their addresses, and the place of
    /// the entry in the list. They belong to that one alone.
    named: HashMap<MacAddress, usize>,
    /// Those that have been reached since the start.
    reached: Mutex<HashMap<MacAddress, Claim>>,
}

impl Claims {
    pub fn of(devices: &[DeviceConfig]) -> Self {
        let mut named = HashMap::new();
        for (number, device) in devices.iter().enumerate() {
            for mac in device.mac.into_iter().chain(device.stands_in_for()) {
                named.entry(mac).or_insert(number);
            }
        }
        Self {
            named,
            ..Self::default()
        }
    }
}

/// A device belongs to the task that has reached it for as long as it is
/// connected. After that it can be found at the address of another one: the
/// router has swapped the two.
#[derive(Clone, Copy)]
pub struct Claim {
    number: usize,
    is_there: bool,
    /// Whether it has been spoken to with its key.
    has_key: bool,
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
    /// Who is there, as the config says or as the device said first.
    mac: Option<MacAddress>,
    /// Whether it sleeps most of the time.
    sleeps: bool,
    /// How many attempts in a row have failed.
    failed: usize,
    /// What the log has said about it since it last worked well.
    said: Vec<Trouble>,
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
        Self {
            mac: config.mac,
            config,
            dial,
            number,
            claims,
            place: Place::new(home, line.clone()),
            line,
            sleeps: false,
            failed: 0,
            said: Vec::new(),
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
                    self.let_go();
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
        let patience = if self.sleeps { SLEEPER } else { CONNECT };
        let stream = timeout(patience, self.dial.dial())
            .await
            .map_err(|_| Trouble::Unreachable)?
            .map_err(|_| Trouble::Unreachable)?;
        let check = |greeting: &Greeting| self.is_expected(greeting);
        let (channel, introduction) = begin(stream, &self.config, check).await?;

        let info = &introduction.info;
        let mac = info.mac_address.parse().map_err(|_| Trouble::Nameless)?;
        let greeting = Greeting {
            name: Some(info.name.clone()),
            mac: Some(info.mac_address.clone()),
        };
        self.is_expected(&greeting)?;
        self.claim(mac)?;
        if self.mac.replace(mac).is_some_and(|before| before != mac) {
            // What the home wants of the one before is not for this one.
            self.line = Arc::default();
            self.place.is_for_another(self.line.clone());
        }
        Ok((channel, introduction))
    }

    /// The device `mac`, as the home knows it.
    fn identity(&self, mac: MacAddress) -> Identity {
        Identity {
            mac,
            known_as: self.config.stands_in_for().unwrap_or(mac),
        }
    }

    /// The device `mac` is this one's as long as it is connected, and so is the
    /// one it stands in for.
    fn claim(&self, mac: MacAddress) -> Result<(), Trouble> {
        let names = [mac, self.identity(mac).known_as];
        let own = Claim {
            number: self.number,
            is_there: true,
            has_key: self.config.key.is_some(),
        };
        let mut claims = self.claims.reached.lock();
        let is_with_another = |name| {
            let claim: Option<&Claim> = claims.get(name);
            claim.is_some_and(|claim| claim.is_there && claim.number != self.number)
        };
        if names.iter().any(is_with_another) {
            return Err(Trouble::Twice);
        }
        claims.extend(names.map(|name| (name, own)));
        drop(claims);
        Ok(())
    }

    /// The device is not connected any more.
    fn let_go(&self) {
        for claim in self.claims.reached.lock().values_mut() {
            claim.is_there &= claim.number != self.number;
        }
    }

    /// Whether this is the device that belongs here, as far as it has said.
    fn is_expected(&self, greeting: &Greeting) -> Result<(), Trouble> {
        let mac: Option<MacAddress> = greeting.mac.as_ref().and_then(|mac| mac.parse().ok());
        if let Some(mac) = mac {
            self.is_right(mac)?;
        }
        let named = greeting.name.as_ref().zip(self.config.name.as_ref());
        if named.is_some_and(|(name, expected)| name != expected) {
            return Err(Trouble::OtherName);
        }
        Ok(())
    }

    /// Whether the device `mac` belongs here.
    fn is_right(&self, mac: MacAddress) -> Result<(), Trouble> {
        if self.config.mac.is_some_and(|right| right != mac) {
            return Err(Trouble::OtherDevice);
        }
        let entry = self.claims.named.get(&mac);
        if entry.is_some_and(|entry| *entry != self.number) {
            return Err(Trouble::Elsewhere);
        }
        let known = self.claims.reached.lock().get(&mac).copied();
        if self.config.key.is_none() && known.is_some_and(|claim| claim.has_key) {
            return Err(Trouble::KeyIsGone);
        }
        match self.mac.filter(|before| *before != mac) {
            // One that was at another address of this home is no stranger. A
            // password is for one device alone, though.
            Some(before) if known.is_none() || self.config.password.is_some() => {
                Err(Trouble::Replaced { before, now: mac })
            }
            _ => Ok(()),
        }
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
        self.place.settle(&self.config.host, who, introduction)?;
        let end = tokio::select! {
            biased;
            () = stopped(stop) => Err(Stopped),
            end = self.exchange(&mut channel) => end,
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

    async fn exchange(&mut self, channel: &mut Channel<D::Stream>) -> Result<End, Stopped> {
        let states = vec![SubscribeStatesRequest {}.body()];
        if let Err(trouble) = channel.send(states).await {
            return Ok(trouble.into());
        }
        let mut orders = self.line.connect();
        let mut pulse = Pulse::new();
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

    /// Say why there is no connection, once for each reason until it has worked
    /// well for a while. A device that is
    /// asleep is no reason.
    fn note(&mut self, end: End) {
        let End::Trouble(trouble) = end else {
            return;
        };
        let is_asleep = self.sleeps && !trouble.waits_for_somebody();
        if is_asleep || self.said.contains(&trouble) {
            return;
        }
        self.said.push(trouble);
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
        channel.send(vec![DisconnectRequest {}.body()]).await?;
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
    /// When to look again whether there was anything.
    look: Instant,
    /// Whether nothing has come since the last look.
    is_quiet: bool,
    /// When the device is given up, if it has been asked and said nothing.
    limit: Option<Instant>,
}

impl Pulse {
    fn new() -> Self {
        Self {
            look: Instant::now() + QUIET,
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
        self.look = now + QUIET;
        let is_quiet = std::mem::replace(&mut self.is_quiet, true);
        if is_quiet && self.limit.is_none() {
            self.limit = Some(now + NO_ANSWER);
        }
        is_quiet
    }
}

#[cfg(test)]
mod tests;
