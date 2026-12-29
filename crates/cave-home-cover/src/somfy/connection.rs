// SPDX-License-Identifier: Apache-2.0
//! The connection between the home and the box, from its start to its stop.
//!
//! The box keeps what happens for whoever has said that they listen, and is
//! asked for it every few seconds. It forgets the listener when it starts anew,
//! or when nobody has asked for ten minutes. Then somebody says it again, and
//! looks at everything, because nobody knows what has happened in between.

use super::line::{Failed, Line};
use super::names::{Missing, Names};
use super::orders::{Motor, Shared};
use super::said::{Device, Event, Setup};
use super::stored::{self, Stored};
use super::things::{self, Beside, PLATFORM};
use super::{SomfyConfig, SomfyError, SomfyStatus};
use crate::LOG;
use crate::shown::Shown;
use cave_home_freeathome::Fingerprint;
use cave_home_hub::feature::cover::{SET_POSITION, SET_TILT_POSITION};
use cave_home_hub::service::{EntityService, ServiceHandle, Whom};
use cave_home_hub::{Control, Home, Refused};
use cave_home_tries::Backoff;
use parking_lot::Mutex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, sleep_until, timeout};

/// How often in a row the box may not answer, or have too much to do, before it
/// is away.
const MISSES: u32 = 3;

/// How long the box has at the end to hear that nobody listens any more.
const GOODBYE: Duration = Duration::from_secs(2);

/// The devices of a Somfy box in the home, for as long as this is not stopped.
/// One that is only dropped ends as well, and its devices then stay as they
/// were last.
#[derive(Debug)]
pub struct Somfy {
    status: Arc<Mutex<SomfyStatus>>,
    /// `overkiz.set_cover_position_and_tilt`. It goes with this.
    _service: Option<ServiceHandle>,
    /// Dropped to end the task.
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

/// Why the connection has ended.
enum End {
    Lost(Failed),
    /// Somebody else is at the address.
    Other,
    /// The home has stopped.
    Stopped,
}

impl From<Failed> for End {
    fn from(failed: Failed) -> Self {
        Self::Lost(failed)
    }
}

impl From<Refused> for End {
    fn from(_: Refused) -> Self {
        Self::Stopped
    }
}

impl Somfy {
    /// Connect `home` with the box of `config`.
    ///
    /// It does not wait for the box: that may start later than the home. How
    /// things are says [`status`](Self::status). To be called in a tokio
    /// runtime.
    ///
    /// # Errors
    /// The address is none, or the file about the box in the data folder cannot
    /// be read.
    pub fn start(config: &SomfyConfig, home: &Home) -> Result<Self, SomfyError> {
        if !is_a_host(&config.host) {
            return Err(SomfyError::Address(config.host.clone()));
        }
        let saved = stored::load(&config.data_dir).map_err(|error| SomfyError::Stored {
            path: config.data_dir.join(stored::FILE_NAME),
            reason: error.to_string(),
        })?;
        let known = saved.as_ref().map(|saved| saved.certificate);
        Line::new(&config.host, config.port, &config.token, known).map_err(SomfyError::NoWay)?;
        let status = Arc::new(Mutex::new(SomfyStatus::Connecting));
        let names = saved.as_ref().map(|saved| saved.names.clone());
        let names = Names::new(config.wishes.clone(), names.unwrap_or_default());
        let shared = Shared::new(config.pace, names);
        // Only a home that has stopped does not take it.
        let service = offer(home, &shared).ok();
        let mut connection = Connection {
            shown: Shown::new(home.clone(), PLATFORM),
            shared,
            config: config.clone(),
            status: status.clone(),
            known,
            saved,
            whole: BTreeMap::new(),
            told: BTreeSet::new(),
            rooms: BTreeMap::new(),
            listener: None,
            was_there: false,
        };
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            tokio::select! {
                () = connection.run() => {}
                _ = stopped => {}
            }
            connection.end().await;
        });
        Ok(Self {
            status,
            _service: service,
            stop: Some(stop),
            task: Some(task),
        })
    }

    /// How things are with the box at the moment.
    #[must_use]
    pub fn status(&self) -> SomfyStatus {
        *self.status.lock()
    }

    /// End the connection, and wait until it has ended. The devices are not
    /// available then.
    pub async fn stop(mut self) {
        drop(self.stop.take());
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Somfy {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// Offer the service that moves a blind and its slats at once (`services.py` of
/// `overkiz`): the motor stops for the second of two orders.
fn offer(home: &Home, shared: &Arc<Shared>) -> Result<ServiceHandle, Refused> {
    let covers = Whom::Platform {
        platform: PLATFORM,
        domain: "cover",
    };
    let service = EntityService::new(PLATFORM, "set_cover_position_and_tilt", covers, |fields| {
        let whole = fields.need("position")?.percent()?;
        let slats = fields.need("tilt_position")?.percent()?;
        Ok((whole.get(), slats.get()))
    });
    let service = service
        .takes(&["position", "tilt_position"])
        .needs(&[SET_POSITION | SET_TILT_POSITION]);
    let shared = shared.clone();
    home.add_service(service, move |asked, (whole, slats)| {
        let shared = shared.clone();
        async move {
            let url = asked.entity.unique_id;
            shared.position_and_slats(&url, whole, slats).await?;
            Ok(None)
        }
    })
}

/// Whether `host` can stand in an address: a name, or an address of either
/// kind, in brackets if it has colons.
#[must_use]
pub fn is_a_host(host: &str) -> bool {
    let address = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'));
    if let Some(address) = address {
        return address.parse::<std::net::Ipv6Addr>().is_ok();
    }
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-._".contains(&byte);
    (1..=253).contains(&host.len()) && host.bytes().all(is_plain)
}

/// What the task has.
struct Connection {
    shown: Shown,
    shared: Arc<Shared>,
    config: SomfyConfig,
    status: Arc<Mutex<SomfyStatus>>,
    /// The certificate the box has to have, `None` before it has taken the
    /// token for the first time.
    known: Option<Fingerprint>,
    /// What is remembered in the data folder.
    saved: Option<Stored>,
    /// The devices as they were when the box last said what they can do.
    whole: BTreeMap<String, Device>,
    /// The doors with one button of which the household has read.
    told: BTreeSet<String>,
    /// The names of the rooms by their ids.
    rooms: BTreeMap<String, String>,
    /// The line and the id under which the box keeps what happens.
    listener: Option<(Arc<Line>, String)>,
    /// Whether the box has answered since it was tried last.
    was_there: bool,
}

impl Connection {
    /// Stay connected until the home stops.
    async fn run(&mut self) {
        let pace = self.config.pace;
        let mut pauses = Backoff::new(pace.first_pause, pace.longest_pause);
        // Since when the box refuses a token that it took before.
        let mut refused: Option<Instant> = None;
        loop {
            self.was_there = false;
            let end = match self.connected().await {
                Ok(never) => match never {},
                Err(end) => end,
            };
            if self.was_there {
                pauses.reset();
            }
            let status = match &end {
                End::Stopped => return,
                End::Other => SomfyStatus::OtherBox,
                End::Lost(Failed::NotSignedIn) => {
                    let since = refused.filter(|_| !self.was_there);
                    let since = *refused.insert(since.unwrap_or_else(Instant::now));
                    // Whoever has a remembered certificate has taken it.
                    if self.known.is_some() && since.elapsed() < pace.refused_patience {
                        SomfyStatus::NotYet
                    } else {
                        SomfyStatus::NotSignedIn
                    }
                }
                End::Lost(Failed::Strange(_)) if !self.was_there => SomfyStatus::NoBox,
                End::Lost(_) => SomfyStatus::Away,
            };
            if let End::Lost(failed) = &end {
                tracing::debug!(target: LOG, "the Somfy box is not there: {failed}");
            }
            if self.lost(status).is_err() {
                return;
            }
            let pause = pauses.next_delay();
            let pause = match status {
                SomfyStatus::NotYet => pace.refused_soon,
                SomfyStatus::NotSignedIn => pace.refused_pause,
                _ => {
                    refused = None;
                    pause
                }
            };
            sleep(pause).await;
        }
    }

    /// Be connected until the connection ends.
    async fn connected(&mut self) -> Result<std::convert::Infallible, End> {
        let SomfyConfig {
            host, port, token, ..
        } = &self.config;
        let line = Line::new(host, *port, token, self.known);
        let line = Arc::new(line.map_err(Failed::Strange)?);
        let begun = self.begin(&line).await;
        if line.is_another() {
            return Err(End::Other);
        }
        begun?;
        let ended = self.listen(&line).await;
        if line.is_another() {
            return Err(End::Other);
        }
        ended
    }

    /// Say who is there, and look at everything for the first time.
    async fn begin(&mut self, line: &Arc<Line>) -> Result<(), End> {
        line.version().await?;
        // Whatever happens from here on is in the news, and not lost.
        let listener = line.register().await?;
        self.listener = Some((line.clone(), listener));
        let setup = line.setup().await?;
        // It has taken the token: it is the box of this home.
        self.known = self.known.or_else(|| line.certificate());
        self.shared.names.lock().learn(&setup.devices);
        self.remember().await;
        self.was_there = true;
        self.shared.connected_by(Some(line.clone()));
        self.take(setup)?;
        let before = std::mem::replace(&mut *self.status.lock(), SomfyStatus::Connected);
        match before {
            SomfyStatus::Connected => {}
            SomfyStatus::Connecting => tracing::info!(target: LOG, "connected to your Somfy box"),
            // Whoever has read what was the matter is to read this as well.
            _ => tracing::warn!(target: LOG, "your Somfy box is there again"),
        }
        Ok(())
    }

    /// Ask for the news again and again.
    async fn listen(&mut self, line: &Arc<Line>) -> Result<std::convert::Infallible, End> {
        let pace = self.config.pace;
        let shared = self.shared.clone();
        let mut misses = 0;
        let mut is_new = false;
        let mut asked_at = Instant::now();
        // A box that has just started knows only half of what it has.
        let mut since = asked_at;
        let mut look_at = since + pace.settle;
        loop {
            self.shared.runs.lock().forget_older(pace.longest_run);
            let is_busy = !self.shared.runs.lock().is_empty();
            let next = asked_at + if is_busy { pace.ask_soon } else { pace.ask };
            tokio::select! {
                () = sleep_until(next) => {}
                () = shared.news.notified() => {
                    self.show()?;
                    continue;
                }
            }
            asked_at = Instant::now();
            let Some((_, listener)) = &self.listener else {
                return Err(Failed::NoListener.into());
            };
            let news = line.news(listener).await;
            match news {
                Ok(events) => {
                    (misses, is_new) = (0, false);
                    if self.hear(events)? {
                        look_at = asked_at;
                    }
                }
                Err(Failed::Silence(_) | Failed::Busy) if misses + 1 < MISSES => {
                    misses += 1;
                    // Longer each time: it has enough to do.
                    asked_at += pace.ask * (misses - 1);
                }
                // It has started anew. Whoever has said so a moment ago and is
                // forgotten again tries it from the beginning, with a pause.
                Err(Failed::NoListener | Failed::Refused(_)) if !is_new => {
                    is_new = true;
                    self.shared.runs.lock().forget();
                    let listener = line.register().await?;
                    self.listener = Some((line.clone(), listener));
                    since = asked_at;
                    look_at = asked_at;
                }
                Err(failed) => return Err(failed.into()),
            }
            if Instant::now() >= look_at {
                match line.setup().await {
                    Ok(setup) => {
                        self.shared.names.lock().learn(&setup.devices);
                        // Names that a box has after a start can be others for a
                        // while, so this waits for longer.
                        if since.elapsed() >= pace.settle * 2 {
                            self.let_go(&setup);
                        }
                        self.remember().await;
                        let is_settled = since.elapsed() >= pace.settle;
                        if is_settled {
                            self.tell_missing(&setup);
                            self.tell_buttons(&setup);
                        }
                        let is_whole = self.take(setup)?;
                        let is_done = is_settled && is_whole;
                        let pause = if is_done {
                            pace.look_again
                        } else {
                            pace.settle
                        };
                        look_at = Instant::now() + pause;
                    }
                    Err(Failed::Silence(_) | Failed::Busy) if misses + 1 < MISSES => misses += 1,
                    Err(failed) => return Err(failed.into()),
                }
            }
        }
    }

    /// Keep the certificate and the names in the data folder, if they are not
    /// there yet.
    async fn remember(&mut self) {
        let Some(certificate) = self.known else {
            return;
        };
        let names = self.shared.names.lock().known().clone();
        let now = Stored { certificate, names };
        if self.saved.as_ref() == Some(&now) {
            return;
        }
        let (folder, stored) = (self.config.data_dir.clone(), now.clone());
        let saving = tokio::task::spawn_blocking(move || stored::save(&folder, stored));
        match saving.await.unwrap_or_else(|error| Err(error.into())) {
            Ok(()) => self.saved = Some(now),
            Err(error) => tracing::warn!(
                target: LOG,
                "your Somfy box could not be remembered in `{}` ({error}) — make the folder \
                 writable for cave-home",
                self.config.data_dir.display()
            ),
        }
    }

    /// What the settings say of a name counts for the device that has it. One
    /// that had it by mistake is what it was.
    fn let_go(&self, setup: &Setup) {
        let gone = self.shared.names.lock().let_go(&setup.devices);
        for (name, device) in gone {
            tracing::warn!(
                target: LOG,
                "what your settings say of `{name}` no longer counts for `{device}` — another \
                 device of your Somfy box has this name now"
            );
        }
    }

    /// Tell the household of the names in its settings that nothing has.
    fn tell_missing(&self, setup: &Setup) {
        let missing = self.shared.names.lock().missing(&setup.devices);
        for Missing { name, now } in missing {
            if let Some(now) = now {
                tracing::warn!(
                    target: LOG,
                    "your Somfy box calls `{name}` now `{now}` — what your settings say of it \
                     still counts, and you can write the new name into them"
                );
            } else {
                tracing::warn!(
                    target: LOG,
                    "your settings say something about `{name}`, and your Somfy box has nothing \
                     with this name"
                );
            }
        }
    }

    /// Tell the household once of each door that waits for its word.
    fn tell_buttons(&mut self, setup: &Setup) {
        for device in &setup.devices {
            let waits = things::waits_for_a_word(device, &self.shared.wish(device));
            if waits && self.told.insert(device.url.clone()) {
                tracing::warn!(
                    target: LOG,
                    "`{}` has one button that opens, stops and closes in turn, so your home \
                     does not move it — with `one_button: true` in your settings it does",
                    device.label
                );
            }
        }
    }

    /// This is everything the box knows. Returns whether it says of everything
    /// what that can do, as far as it ever has.
    fn take(&mut self, setup: Setup) -> Result<bool, Refused> {
        let mut is_whole = true;
        let mut devices = setup.devices;
        for device in &mut devices {
            if device.is_whole() {
                self.whole.insert(device.url.clone(), device.clone());
            } else if let Some(before) = self.whole.get(&device.url) {
                device.is_still(before);
                is_whole = false;
            } else if things::is_mute(device, &self.shared.wish(device)) {
                // Nobody can ask it for anything yet.
                device.is_mute = true;
                is_whole = false;
            }
        }
        self.rooms = setup.rooms;
        let devices = devices.into_iter();
        *self.shared.devices.lock() = devices.map(|one| (one.url.clone(), one)).collect();
        self.show()?;
        Ok(is_whole)
    }

    /// Have the home show everything as it is known.
    fn show(&mut self) -> Result<(), Refused> {
        let devices = self.shared.devices.lock().clone();
        let mut all = Vec::new();
        for (url, device) in &devices {
            let beside = self.beside(device);
            let motor = |button| -> Arc<dyn Control> {
                Arc::new(Motor {
                    url: url.clone(),
                    button,
                    shared: self.shared.clone(),
                })
            };
            all.extend(things::things(device, &beside, motor));
        }
        // Whoever hears that the wind is known again finds the awning there.
        all.sort_by_key(|thing| thing.control.is_none());
        self.shown.show(all)
    }

    /// What is known about `device` besides what it says.
    fn beside(&self, device: &Device) -> Beside {
        let url = device.url.as_str();
        let wish = self.shared.wish(device);
        let room = device.room.as_ref();
        let mut runs = self.shared.runs.lock();
        runs.is_somewhere(url, |goal| things::is_at(device, &wish, goal));
        Beside {
            wish,
            room: room.and_then(|id| self.rooms.get(id).cloned()),
            way: runs.way(url),
            problem: runs.problem(url),
            pressed: runs.pressed(url),
        }
    }

    /// This has happened. Returns whether somebody has to look at everything.
    fn hear(&mut self, events: Vec<Event>) -> Result<bool, Refused> {
        if events.is_empty() {
            return self.show().map(|()| false);
        }
        let mut look = false;
        let mut gone = Vec::new();
        // How it has begun and how it has ended can be in the same news, and
        // the end is what counts.
        let mut goings = BTreeMap::new();
        for event in events {
            match event {
                Event::States(url, states) => {
                    look |= !self.change(&url, |device| device.states.extend(states));
                    // Whoever says something can be reached.
                    let device = self.shared.devices.lock().get(&url).cloned();
                    if let Some(device) = device {
                        self.reaches(device.gateway(), true);
                    }
                }
                Event::Box(number, is_there) => self.reaches(&number, is_there),
                // A box that has started anew announces what it has once more, and
                // knows only half of it yet.
                Event::Created(url) => look |= !self.shared.devices.lock().contains_key(&url),
                Event::Registered(id, commands) => self.others_want(&id, &commands),
                Event::Available(url, is_available) => {
                    look |= !self.change(&url, |device| {
                        device.is_available = is_available;
                        if !is_available {
                            // It is out of date, and would say otherwise.
                            device.states.remove("core:StatusState");
                        }
                    });
                }
                Event::Changed => look = true,
                Event::Removed(url) => {
                    self.shared.devices.lock().remove(&url);
                    self.whole.remove(&url);
                    gone.push(url);
                }
                Event::Execution(id, progress) => drop(goings.insert(id, progress)),
            }
        }
        for (id, progress) in goings {
            let failed = self.shared.runs.lock().goes_on(&id, progress);
            if let Some((url, why)) = failed {
                let name = self.name(&url);
                tracing::warn!(
                    target: LOG,
                    "`{name}` did not do what it was asked: {why} — look at it before you try again"
                );
            }
        }
        if !gone.is_empty() {
            let is_of = |id: &str, url: &str| {
                let rest = id.strip_prefix(url);
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
            };
            self.shown
                .remove(|id| gone.iter().any(|url| is_of(id, url)))?;
        }
        self.show()?;
        Ok(look)
    }

    /// The box with this `number` can be reached, or not.
    fn reaches(&self, number: &str, is_there: bool) {
        let mut devices = self.shared.devices.lock();
        for device in devices.values_mut() {
            if device.gateway() == number {
                device.has_its_box = is_there;
            }
        }
    }

    /// Somebody has the box do `commands`: the home itself, or the app.
    fn others_want(&self, id: &str, commands: &[(String, String)]) {
        for (url, command) in commands {
            let device = self.shared.devices.lock().get(url).cloned();
            let Some(device) = device else { continue };
            let way = things::way_of(&device, &self.shared.wish(&device), command);
            self.shared.runs.lock().by_others(id, url, command, way);
        }
    }

    /// Change what is known of the device `url`. Returns whether there is one.
    fn change(&self, url: &str, how: impl FnOnce(&mut Device)) -> bool {
        let mut devices = self.shared.devices.lock();
        devices.get_mut(url).map(how).is_some()
    }

    /// What the household calls the device `url`.
    fn name(&self, url: &str) -> String {
        let device = self.shared.devices.lock().get(url).cloned();
        device.map_or_else(
            || url.to_owned(),
            |device| self.beside(&device).wish.name.unwrap_or(device.label),
        )
    }

    /// The box is not there, and nobody knows how anything is.
    fn lost(&mut self, status: SomfyStatus) -> Result<(), Refused> {
        self.shared.connected_by(None);
        self.shared.runs.lock().forget();
        self.listener = None;
        let before = std::mem::replace(&mut *self.status.lock(), status);
        if before != status {
            tracing::warn!(target: LOG, "{}", status.message().unwrap_or_default());
        }
        self.shown.hide()
    }

    async fn end(&mut self) {
        self.shared.connected_by(None);
        // Whoever waits for a motor does not wait any longer.
        self.shared.runs.lock().forget();
        // A home that has stopped says so, and shows nothing any more.
        let _ = self.shown.hide();
        *self.status.lock() = SomfyStatus::Stopped;
        if let Some((line, listener)) = self.listener.take() {
            let _ = timeout(GOODBYE, line.unregister(&listener)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_a_host;

    #[test]
    fn a_host_is_a_name_or_an_address() {
        for host in [
            "192.0.2.30",
            "gateway-1234-1234-1234.local",
            "[2001:db8::1]",
        ] {
            assert!(is_a_host(host), "{host}");
        }
        for host in [
            "",
            "two words",
            "https://192.0.2.30",
            "me@example.com",
            "example.com/x",
            "192.0.2.30:8443",
            "[x]",
        ] {
            assert!(!is_a_host(host), "{host}");
        }
    }
}
