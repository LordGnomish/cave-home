// SPDX-License-Identifier: Apache-2.0
//! The connection between the home and its access point, from its start to its
//! stop.
//!
//! The access point says on the WebSocket what changes. When that is open,
//! everything it knows is asked for, so that nothing is missed that has
//! happened before. What it says while the answer is on its way is newer than
//! the answer, and is put on top of it.

use super::shown::Shown;
use super::stored;
use super::things::{Thing, View, press, things};
use super::way::Link;
use super::{FreeAtHomeConfig, FreeAtHomeStatus, LOG};
use crate::client::{Events, FreeAtHomeClient};
use crate::config::ClientConfig;
use crate::error::{FreeAtHomeError, Result as ClientResult};
use crate::event::{DatapointUpdate, FreeAtHomeEvent};
use crate::reconnect::Backoff;
use crate::tls::{AccessPointCertificate, Fingerprint};
use cave_home_free_home::{Channel, ChannelId, DatapointId, DeviceSerial, Lang, SysAp};
use cave_home_hub::{Home, Refused};
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, sleep_until};

/// The things of a free@home system in the home, for as long as this is not
/// stopped. One that is only dropped ends as well, and its things then stay as
/// they were last.
#[derive(Debug)]
pub struct FreeAtHome {
    shared: Arc<Shared>,
    /// Dropped to end the task.
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

struct Shared {
    status: Mutex<FreeAtHomeStatus>,
    client: FreeAtHomeClient,
    link: Arc<Link>,
}

impl fmt::Debug for Shared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shared")
            .field("status", &*self.status.lock())
            .finish_non_exhaustive()
    }
}

/// Why the connection has ended.
enum End {
    /// The access point is not there, or does not answer as one.
    Lost(FreeAtHomeError),
    /// The home has stopped.
    Stopped,
}

impl From<FreeAtHomeError> for End {
    fn from(error: FreeAtHomeError) -> Self {
        Self::Lost(error)
    }
}

impl From<Refused> for End {
    fn from(_: Refused) -> Self {
        Self::Stopped
    }
}

impl FreeAtHome {
    /// Connect `home` with the access point of `config`.
    ///
    /// It does not wait for the access point: that may start later than the
    /// home. How things are says [`status`](Self::status). To be called in a
    /// tokio runtime.
    ///
    /// # Errors
    /// The address is none, or the file about the access point in the data
    /// folder cannot be read.
    pub fn start(config: &FreeAtHomeConfig, home: &Home) -> Result<Self, FreeAtHomeError> {
        let known = match config.certificate {
            Some(given) => Some(given),
            None => stored::load(&config.data_dir).map_err(|error| FreeAtHomeError::Stored {
                path: config.data_dir.join(stored::FILE_NAME),
                reason: error.to_string(),
            })?,
        };
        let certificate = AccessPointCertificate::new(known);
        let address = ClientConfig::new(&config.address, config.credentials.clone());
        let client = FreeAtHomeClient::new(address, &certificate)?;
        let link = Arc::new(Link::new(client.clone()));
        let shared = Arc::new(Shared {
            status: Mutex::new(FreeAtHomeStatus::Connecting),
            client,
            link: link.clone(),
        });
        let mut connection = Connection {
            shown: Shown::new(home.clone(), link, config.pace.patience),
            shared: shared.clone(),
            config: config.clone(),
            // A given one takes the place of the one that was remembered.
            to_remember: config.certificate,
            house: None,
            has_looked: false,
            unplaced: 0,
            is_said_new_lock: false,
            is_said_old_lock: false,
        };
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            tokio::select! {
                () = connection.run() => {}
                _ = stopped => {}
            }
            connection.end();
        });
        Ok(Self {
            shared,
            stop: Some(stop),
            task: Some(task),
        })
    }

    /// How things are with the access point at the moment.
    #[must_use]
    pub fn status(&self) -> FreeAtHomeStatus {
        *self.shared.status.lock()
    }

    /// The certificate of whatever has answered at the address last. When that
    /// is [another one](FreeAtHomeStatus::OtherAccessPoint) and a person says
    /// that it is the right one, it is to be given in
    /// [`FreeAtHomeConfig::certificate`].
    #[must_use]
    pub fn certificate(&self) -> Option<Fingerprint> {
        self.shared.client.certificate().last()
    }

    /// Numbers about the connection, in the text format of Prometheus.
    #[must_use]
    pub fn metrics(&self) -> String {
        self.shared.client.metrics().render()
    }

    /// End the connection, and wait until it has ended. The things are not
    /// available then.
    pub async fn stop(mut self) {
        drop(self.stop.take());
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for FreeAtHome {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            self.shared.link.is_up(false);
        }
    }
}

/// An interruption up to this length is not worth a word.
const UNSEEN: Duration = Duration::from_secs(5);

/// What the task has.
struct Connection {
    shown: Shown,
    shared: Arc<Shared>,
    config: FreeAtHomeConfig,
    /// The certificate that is not in the data folder yet.
    to_remember: Option<Fingerprint>,
    /// What the access point has said, `None` before it has said anything.
    house: Option<SysAp>,
    /// Whether the access point has answered since it was tried last.
    has_looked: bool,
    unplaced: usize,
    /// Whether the log says that a door opener is not shown, and that one from
    /// before is.
    is_said_new_lock: bool,
    is_said_old_lock: bool,
}

type Address = (String, ChannelId, DatapointId);
type Look = Pin<Box<dyn Future<Output = ClientResult<SysAp>> + Send>>;

fn address(update: &DatapointUpdate) -> Address {
    let serial = update.serial().to_string();
    (serial, update.channel(), update.datapoint())
}

/// What has been said while an answer is on its way.
#[derive(Default)]
struct Since {
    values: HashMap<Address, DatapointUpdate>,
    removed: HashMap<String, DeviceSerial>,
}

impl Since {
    fn hear(&mut self, events: &[FreeAtHomeEvent]) {
        for event in events {
            match event {
                FreeAtHomeEvent::DatapointUpdate(update) => {
                    self.values.insert(address(update), update.clone());
                }
                FreeAtHomeEvent::DeviceRemoved(serial) => {
                    self.removed.insert(serial.to_string(), serial.clone());
                }
                FreeAtHomeEvent::DeviceAdded(serial) | FreeAtHomeEvent::DeviceChanged(serial) => {
                    self.removed.remove(serial.as_str());
                }
                FreeAtHomeEvent::Unreadable => {}
            }
        }
    }

    /// Put it on top of `house`.
    fn onto(self, house: &mut SysAp) {
        house
            .devices
            .retain(|device| !self.removed.contains_key(device.serial.as_str()));
        for update in self.values.into_values() {
            let (channel, point) = (update.channel(), update.datapoint());
            house.set_value(update.serial(), channel, point, update.value());
        }
    }
}

/// Everything the access point knows at the start of a connection, and what it
/// has said in the meantime.
struct First {
    house: SysAp,
    /// What has changed since the answer was made: somebody may have rung.
    presses: Vec<DatapointUpdate>,
    /// The devices that somebody has removed.
    removed: Vec<DeviceSerial>,
    /// Whether a device was announced that may not be in the answer.
    is_news: bool,
}

/// Tells what somebody does from what the access point repeats: after a
/// connection is made it says once more how everything is, for up to a minute
/// after its own start.
struct Repeats {
    until: Instant,
    heard: HashSet<Address>,
}

impl Repeats {
    /// Whether `update` only says once more what was known before.
    fn has(&mut self, update: &DatapointUpdate, before: Option<&str>) -> bool {
        Instant::now() < self.until
            && self.heard.insert(address(update))
            && before == Some(update.value())
    }
}

impl Connection {
    /// Stay connected until the home stops.
    async fn run(&mut self) {
        let pace = self.config.pace;
        let mut pauses = Backoff::new(pace.first_pause, pace.longest_pause);
        loop {
            let started = Instant::now();
            self.has_looked = false;
            let error = match self.connected().await {
                Ok(()) => FreeAtHomeError::WebSocket("the connection has ended".to_owned()),
                Err(End::Lost(error)) => error,
                Err(End::Stopped) => return,
            };
            self.shared.client.metrics().set_connected(false);
            self.shared.client.metrics().record_reconnect();
            if self.has_looked && started.elapsed() > pace.longest_pause {
                pauses.reset();
            }
            let mut pause = pauses.next_delay();
            if matches!(error, FreeAtHomeError::Auth(_)) {
                // A password does not become right by trying it often.
                pause = pace.longest_pause.max(pause);
            }
            if self.has_looked && pause <= UNSEEN {
                // It was there a moment ago, and may be there again in the next.
                tracing::debug!(target: LOG, "the connection is lost: {error}");
            } else if self.lost(&error).is_err() {
                return;
            }
            sleep(pause).await;
        }
    }

    /// Be connected until the connection ends.
    async fn connected(&mut self) -> Result<(), End> {
        let pace = self.config.pace;
        let client = self.shared.client.clone();
        let link = self.shared.link.clone();
        client.certificate().try_again();
        let mut events = client.events(pace.ping).await?;
        let mut repeats = Repeats {
            until: Instant::now() + pace.repeats,
            heard: HashSet::new(),
        };
        let first = Self::first_look(&client, &mut events, &mut repeats).await?;
        let mut looked_at = Instant::now();
        let mut look_at = looked_at + self.take(first.house).await?;
        self.has_looked = true;
        for serial in &first.removed {
            self.shown.remove(serial)?;
        }
        self.press(&first.presses)?;
        if first.is_news {
            look_at = look_at.min(soon(looked_at, &pace));
        }

        let mut look: Option<(Look, Since)> = None;
        loop {
            tokio::select! {
                said = events.next() => {
                    let Some(said) = said? else {
                        return Ok(());
                    };
                    if let Some((_, since)) = &mut look {
                        since.hear(&said);
                    }
                    if self.hear(&said, &mut repeats)? {
                        look_at = look_at.min(soon(looked_at, &pace));
                    }
                }
                () = sleep_until(look_at), if look.is_none() => {
                    looked_at = Instant::now();
                    look_at = looked_at + pace.look_again;
                    let client = client.clone();
                    let asking = async move { client.configuration().await };
                    look = Some((Box::pin(asking), Since::default()));
                }
                house = answer(&mut look) => {
                    let since = look.take().map(|(_, since)| since).unwrap_or_default();
                    let mut house = house?;
                    since.onto(&mut house);
                    let after = self.take(house).await?;
                    look_at = look_at.min(looked_at + after);
                }
                () = link.pressed.notified() => self.shown.presses()?,
                () = link.troubled.notified() => {
                    look_at = look_at.min(soon(looked_at, &pace));
                }
            }
        }
    }

    /// Ask for everything, and listen in the meantime.
    async fn first_look(
        client: &FreeAtHomeClient,
        events: &mut Events,
        repeats: &mut Repeats,
    ) -> Result<First, End> {
        let mut since = Since::default();
        let mut said_so_far = Vec::new();
        let mut is_news = false;
        let mut answer = std::pin::pin!(client.configuration());
        loop {
            tokio::select! {
                house = &mut answer => {
                    let mut house = house?;
                    said_so_far.retain(|update: &DatapointUpdate| {
                        let (channel, point) = (update.channel(), update.datapoint());
                        let before =
                            house.set_value(update.serial(), channel, point, update.value());
                        before.is_some_and(|before| before.as_deref() != Some(update.value()))
                    });
                    let removed = since.removed.values().cloned().collect();
                    since.onto(&mut house);
                    return Ok(First {
                        house,
                        presses: said_so_far,
                        removed,
                        is_news,
                    });
                }
                said = events.next() => {
                    let Some(said) = said? else {
                        let error = "the connection has ended".to_owned();
                        return Err(FreeAtHomeError::WebSocket(error).into());
                    };
                    is_news |= said.iter().any(FreeAtHomeEvent::asks_for_a_look);
                    let updates = said.iter().filter_map(FreeAtHomeEvent::as_datapoint_update);
                    for update in updates {
                        repeats.heard.insert(address(update));
                        said_so_far.push(update.clone());
                    }
                    since.hear(&said);
                }
            }
        }
    }

    /// This is what the access point knows. It has taken the name and the
    /// password, so it is the one of this home. Returns after how long
    /// somebody has to look again.
    async fn take(&mut self, house: SysAp) -> Result<Duration, End> {
        let certificate = self.shared.client.certificate().settle();
        let certificate = certificate
            .map_err(|_| FreeAtHomeError::WebSocket("it has shown no certificate".to_owned()))?;
        self.shared.link.is_up(true);
        if let Some(first) = certificate {
            self.to_remember = Some(first);
        }
        if let Some(certificate) = self.to_remember {
            let folder = self.config.data_dir.clone();
            let saving = tokio::task::spawn_blocking(move || stored::save(&folder, certificate));
            match saving.await.unwrap_or_else(|error| Err(error.into())) {
                Ok(()) => self.to_remember = None,
                Err(error) => tracing::warn!(
                    target: LOG,
                    "your free@home system could not be remembered in `{}` ({error}) — make the \
                     folder writable for cave-home",
                    self.config.data_dir.display()
                ),
            }
        }
        self.house = Some(house);
        let is_missing = self.show()?;
        self.shared.client.metrics().set_connected(true);
        let before =
            std::mem::replace(&mut *self.shared.status.lock(), FreeAtHomeStatus::Connected);
        if before != FreeAtHomeStatus::Connected {
            tracing::info!(target: LOG, "connected to free@home");
        }
        let pace = self.config.pace;
        Ok(if is_missing {
            pace.patience.min(pace.look_again)
        } else {
            pace.look_again
        })
    }

    /// Have the home show everything. Returns whether something is missing.
    fn show(&mut self) -> Result<bool, Refused> {
        let Some(house) = &self.house else {
            return Ok(false);
        };
        let mut view = View::of(house, self.config.language);
        let are_wanted = self.config.locks;
        if are_wanted != Some(true) {
            // Rules go by one that was there before: it stays until somebody says no.
            let before = are_wanted.map_or_else(|| self.shown.locks(), |_| HashSet::new());
            let (mut has_old, mut has_new) = (false, false);
            view.things.retain(|thing| {
                let is_lock = thing.domain == "lock";
                let is_old = is_lock && before.contains(&thing.unique_id);
                has_old |= is_old;
                has_new |= is_lock && !is_old;
                !is_lock || is_old
            });
            if has_old && !std::mem::replace(&mut self.is_said_old_lock, true) {
                tracing::warn!(
                    target: LOG,
                    "free@home has a door opener that was in your home before, so it stays: door \
                     openers have not been tried with a real one yet; write `locks: true` below \
                     `freeathome:` in configuration.yaml if you want it, and `locks: false` if not"
                );
            }
            let is_news = has_new && are_wanted.is_none();
            if is_news && !std::mem::replace(&mut self.is_said_new_lock, true) {
                tracing::warn!(
                    target: LOG,
                    "free@home has a door opener, and your home does not show it: door openers \
                     have not been tried with a real one yet; if you want it all the same, write \
                     `locks: true` below `freeathome:` in configuration.yaml"
                );
            }
        }
        if view.unplaced != std::mem::replace(&mut self.unplaced, view.unplaced)
            && view.unplaced > 0
        {
            let things = match view.unplaced {
                1 => "one thing of free@home is".to_owned(),
                many => format!("{many} things of free@home are"),
            };
            tracing::warn!(
                target: LOG,
                "{things} in no room and not shown — what you want in your home needs a room in the \
                 free@home app"
            );
        }
        self.shown.show(&view)
    }

    /// The access point has said something. Returns whether somebody has to
    /// look at everything.
    fn hear(&mut self, said: &[FreeAtHomeEvent], repeats: &mut Repeats) -> Result<bool, Refused> {
        let Some(house) = &mut self.house else {
            return Ok(true);
        };
        let look = said.iter().any(FreeAtHomeEvent::asks_for_a_look);
        let mut presses = Vec::new();
        let mut changed: BTreeMap<(String, ChannelId), DeviceSerial> = BTreeMap::new();
        for event in said {
            match event {
                FreeAtHomeEvent::DatapointUpdate(update) => {
                    let (serial, channel) = (update.serial(), update.channel());
                    let point = update.datapoint();
                    self.shared.client.metrics().inc_state_changes();
                    let Some(before) = house.set_value(serial, channel, point, update.value())
                    else {
                        // A thing nobody knows has values of its own: a new one
                        // is announced as well.
                        continue;
                    };
                    if !repeats.has(update, before.as_deref()) {
                        presses.push(update.clone());
                    }
                    changed.insert((serial.to_string(), channel), serial.clone());
                }
                FreeAtHomeEvent::DeviceAdded(_)
                | FreeAtHomeEvent::DeviceChanged(_)
                | FreeAtHomeEvent::Unreadable => {}
                FreeAtHomeEvent::DeviceRemoved(serial) => {
                    house.devices.retain(|device| device.serial != *serial);
                    self.shown.remove(serial)?;
                }
            }
        }
        let language = self.config.language;
        for ((_, channel), serial) in &changed {
            for thing in find(house, serial, *channel, language)
                .into_iter()
                .flat_map(|found| found.1)
            {
                self.shown.refresh(&thing)?;
            }
        }
        self.press(&presses)?;
        Ok(look)
    }

    /// Report what `updates` say that somebody has pressed.
    fn press(&mut self, updates: &[DatapointUpdate]) -> Result<(), Refused> {
        let Some(house) = &self.house else {
            return Ok(());
        };
        // What is written to an input is a command, and nobody's finger.
        for update in updates.iter().filter(|one| !one.datapoint().is_input()) {
            let Some((channel, things)) = find(
                house,
                update.serial(),
                update.channel(),
                self.config.language,
            ) else {
                continue;
            };
            let mut points = channel.datapoints().iter();
            let point = points.find(|point| point.id == update.datapoint());
            let event =
                point.and_then(|point| press(channel.function(), point.pairing?, update.value()));
            if let Some(event) = event {
                for thing in things {
                    self.shown.press(&thing, event)?;
                }
            }
        }
        Ok(())
    }

    /// The access point cannot be reached, for the reason `error`.
    fn lost(&mut self, error: &FreeAtHomeError) -> Result<(), Refused> {
        let certificate = self.shared.client.certificate();
        let status = if certificate.is_other() {
            FreeAtHomeStatus::OtherAccessPoint
        } else if matches!(error, FreeAtHomeError::Auth(_)) {
            FreeAtHomeStatus::NotSignedIn
        } else {
            FreeAtHomeStatus::Away
        };
        certificate.start_again();
        self.shared.link.is_up(false);
        let before = std::mem::replace(&mut *self.shared.status.lock(), status);
        if before != status {
            // Whoever has started this tells it to the person, with the status.
            tracing::debug!(target: LOG, "free@home is not there ({status:?}): {error}");
        }
        self.shown.nothing_is_known()
    }

    fn end(&self) {
        self.shared.link.is_up(false);
        self.shared.client.metrics().set_connected(false);
        // A home that has stopped says so, and shows nothing any more.
        let _ = self.shown.end();
        *self.shared.status.lock() = FreeAtHomeStatus::Stopped;
    }
}

/// A channel, and the things it is in the home.
fn find<'h>(
    house: &'h SysAp,
    serial: &DeviceSerial,
    id: ChannelId,
    language: Lang,
) -> Option<(&'h Channel, Vec<Thing>)> {
    let device = house.device(serial)?;
    let channel = device.channels.iter().find(|channel| channel.id() == id)?;
    Some((channel, things(device, channel, language)))
}

/// When somebody may look at everything, having done so at `looked_at`: soon,
/// but not all the time, because that is a lot for the access point to say.
fn soon(looked_at: Instant, pace: &super::Pace) -> Instant {
    (Instant::now() + pace.look_soon).max(looked_at + pace.look_gap)
}

/// The answer to `look`, or nothing for ever if nobody has asked.
async fn answer(look: &mut Option<(Look, Since)>) -> ClientResult<SysAp> {
    match look {
        Some((asking, _)) => asking.await,
        None => std::future::pending().await,
    }
}
