// SPDX-License-Identifier: Apache-2.0
//! The connection between the home and its bridge, from its start to its stop.
//!
//! The bridge says what changes in a stream that stays open. When it is
//! opened, everything the bridge knows is asked for, so that nothing is missed
//! that has happened before. The stream comes first and the look after it:
//! what happens in between is then in the stream.

use super::light::LightChange;
use super::link::Link;
use super::pairing::{PairedBridge, StoredError};
use super::shown::{Shown, Ways};
use super::view::{View, presses};
use super::words::Language;
use crate::errors::{HueError, HueResult};
use crate::tls::BridgeCertificate;
use crate::v2::controllers::base::V2Request;
use crate::v2::events::{CONNECTION_TIMEOUT, HueEvent};
use crate::v2::eventstream::OpenStream;
use crate::v2::state::Resources;
use cave_home_hub::{ControlError, Home, Refused};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, sleep_until};

/// The settings of the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HueConfig {
    /// The data folder, with the bridge that was paired.
    pub data_dir: PathBuf,
    /// The language of the names that a sensor or a button gets.
    pub language: Language,
}

/// How things are with the bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HueStatus {
    /// It has not answered yet since the start.
    Connecting,
    Connected,
    /// It does not answer. It is tried again and again.
    Away,
    /// It does not know this home any more.
    PairAgain,
    /// What is at its address has another certificate: another device, or the
    /// bridge after it was reset.
    OtherBridge,
    /// The connection or the home has been stopped.
    Stopped,
}

impl HueStatus {
    /// What is the matter and what to do about it, `None` if there is nothing
    /// to do.
    #[must_use]
    pub const fn message(self, language: Language) -> Option<&'static str> {
        let texts = match self {
            Self::Connecting | Self::Connected | Self::Stopped => return None,
            Self::Away => [
                "Your Hue bridge is not responding. Check that it has power and is connected to \
                 your home network. If your home network has given it a new address, add the \
                 bridge again.",
                "Deine Hue Bridge antwortet nicht. Prüfe, ob sie Strom hat und mit deinem \
                 Heimnetz verbunden ist. Hat sie im Heimnetz eine neue Adresse bekommen, füge die \
                 Bridge neu hinzu.",
                "Hue Bridge yanıt vermiyor. Elektriği var mı, ev ağına bağlı mı, kontrol et. Ev \
                 ağında adresi değiştiyse Bridge'i yeniden ekle.",
            ],
            Self::PairAgain => [
                "Your Hue bridge does not know your home any more. Add the bridge again and press \
                 its button when you are asked to.",
                "Deine Hue Bridge kennt dein Zuhause nicht mehr. Füge die Bridge neu hinzu und \
                 drücke ihren Knopf, wenn du darum gebeten wirst.",
                "Hue Bridge artık evini tanımıyor. Bridge'i yeniden ekle ve istendiğinde \
                 düğmesine bas.",
            ],
            Self::OtherBridge => [
                "This is not the Hue bridge that you added. If you have replaced or reset it, add \
                 the bridge again.",
                "Das ist nicht die Hue Bridge, die du hinzugefügt hast. Hast du sie ersetzt oder \
                 zurückgesetzt, füge die Bridge neu hinzu.",
                "Bu, eklediğin Hue Bridge değil. Bridge'i değiştirdiysen ya da sıfırladıysan onu \
                 yeniden ekle.",
            ],
        };
        Some(language.of(texts))
    }
}

/// How often and how soon something is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// The time between two commands for lamps, and for groups.
    pub light_gap: Duration,
    pub group_gap: Duration,
    /// The pause before the bridge is tried again. Each one is twice as long
    /// as the one before, up to the longest.
    pub first_pause: Duration,
    pub longest_pause: Duration,
    /// After so long without a word in the stream somebody looks whether it
    /// has gone deaf. The bridge itself says nothing for hours if nothing
    /// changes.
    pub quiet: Duration,
    /// After so long somebody looks again when something is not known or
    /// missing.
    pub look_again: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            light_gap: Duration::from_millis(100),
            group_gap: Duration::from_secs(1),
            first_pause: Duration::from_millis(500),
            longest_pause: Duration::from_secs(30),
            quiet: CONNECTION_TIMEOUT,
            look_again: Duration::from_secs(10),
        }
    }
}

/// The lamps, sensors and buttons of the paired bridge in the home, for as
/// long as this is not stopped. One that is only dropped ends as well, and its
/// lamps then stay as they were last.
#[derive(Debug)]
pub struct HueDevices {
    shared: Arc<Shared>,
    /// Dropped to end the task.
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

struct Shared {
    status: Mutex<HueStatus>,
    ways: Ways,
    link: Arc<Link>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("status", &*self.status.lock())
            .finish_non_exhaustive()
    }
}

/// Why the connection has ended.
enum End {
    /// The bridge is not there, or does not answer as one.
    Lost(HueError),
    /// The home has stopped.
    Stopped,
}

impl From<HueError> for End {
    fn from(error: HueError) -> Self {
        Self::Lost(error)
    }
}

impl From<Refused> for End {
    fn from(_: Refused) -> Self {
        Self::Stopped
    }
}

impl HueDevices {
    /// Connect `home` with the bridge that was paired in the data folder.
    ///
    /// It does not wait for the bridge: that may start later than the home.
    /// To be called in a tokio runtime.
    ///
    /// # Errors
    /// No bridge has been paired, or what is known of it cannot be read.
    pub fn start(config: &HueConfig, home: &Home) -> Result<Self, StoredError> {
        Self::start_at(config, home, Pace::default())
    }

    pub(super) fn start_at(
        config: &HueConfig,
        home: &Home,
        pace: Pace,
    ) -> Result<Self, StoredError> {
        let paired = PairedBridge::load(&config.data_dir)?;
        let (transport, certificate) =
            paired
                .transport()
                .map_err(|error| StoredError::Unreadable {
                    path: config.data_dir.clone(),
                    reason: std::io::Error::other(error),
                })?;
        let link = Arc::new(Link::new(transport, pace.light_gap, pace.group_gap));
        let ways = Ways::default();
        let shared = Arc::new(Shared {
            status: Mutex::new(HueStatus::Connecting),
            ways: ways.clone(),
            link: link.clone(),
        });
        let mut connection = Connection {
            shown: Shown::new(home.clone(), link, ways, pace.look_again),
            shared: shared.clone(),
            certificate,
            known: Resources::default(),
            language: config.language,
            pace,
            has_looked: false,
            look_at: None,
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

    /// How things are with the bridge at the moment.
    #[must_use]
    pub fn status(&self) -> HueStatus {
        *self.shared.status.lock()
    }

    /// Switch the lamp or the group `entity_id` on, as `change` says.
    ///
    /// The services of the home take a brightness and nothing else, so this is
    /// the way to a colour until they do. It is answered when the bridge has
    /// taken it.
    ///
    /// # Errors
    /// The bridge has not taken it, or this is no lamp of the bridge, or none
    /// that can do that.
    pub async fn set_light(
        &self,
        entity_id: &str,
        change: LightChange,
    ) -> Result<(), ControlError> {
        let way = self.shared.ways.lock().get(entity_id).cloned();
        way.ok_or(ControlError::NotSupported)?.turn_on(change).await
    }

    /// End the connection, and wait until it has ended. The lamps are not
    /// available then.
    pub async fn stop(mut self) {
        drop(self.stop.take());
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for HueDevices {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            self.shared.link.is_up(false);
        }
    }
}

/// What the task has.
struct Connection {
    shown: Shown,
    shared: Arc<Shared>,
    certificate: Arc<BridgeCertificate>,
    known: Resources,
    language: Language,
    pace: Pace,
    /// Whether the bridge has answered since it was tried last.
    has_looked: bool,
    /// When somebody has to look again.
    look_at: Option<Instant>,
}

impl Connection {
    /// Stay connected until the home stops.
    async fn run(&mut self) {
        let mut pause = self.pace.first_pause;
        loop {
            let started = Instant::now();
            self.has_looked = false;
            let error = match self.connected().await {
                Ok(()) => HueError::Transport("the stream has ended".to_owned()),
                Err(End::Lost(error)) => error,
                Err(End::Stopped) => return,
            };
            if self.has_looked {
                // It was there a moment ago, and may be there again in the next.
                tracing::info!(target: "cave_home_hue", "the connection to the bridge is lost: {error}");
                if started.elapsed() > self.pace.longest_pause {
                    pause = self.pace.first_pause;
                }
            } else if self.lost(&error).is_err() {
                return;
            }
            sleep(pause).await;
            pause = (pause * 2).min(self.pace.longest_pause);
        }
    }

    /// Be connected until the connection ends.
    async fn connected(&mut self) -> Result<(), End> {
        let link = self.shared.link.clone();
        let mut stream = OpenStream::open(link.transport(), "").await?;
        self.look().await?;
        self.has_looked = true;
        let mut quiet_until = Instant::now() + self.pace.quiet;
        loop {
            let look_at = self.look_at.unwrap_or(quiet_until).min(quiet_until);
            tokio::select! {
                events = stream.next() => {
                    let Some(events) = events? else {
                        return Ok(());
                    };
                    quiet_until = Instant::now() + self.pace.quiet;
                    for event in &events {
                        self.hear(event)?;
                    }
                    let unread = stream.take_unread();
                    if unread > 0 {
                        tracing::debug!(target: "cave_home_hue", "{unread} events are not understood");
                        self.look_soon();
                    }
                }
                () = sleep_until(look_at) => {
                    let is_quiet = Instant::now() >= quiet_until;
                    let has_changed = self.look().await?;
                    if is_quiet && has_changed {
                        // The stream has kept that to itself.
                        return Ok(());
                    }
                    if is_quiet {
                        quiet_until = Instant::now() + self.pace.quiet;
                    }
                }
                () = link.troubled.notified() => {
                    self.look().await?;
                }
            }
        }
    }

    /// Ask the bridge for everything it knows. Returns whether that is
    /// something new.
    async fn look(&mut self) -> Result<bool, End> {
        self.look_at = None;
        let link = self.shared.link.clone();
        let everything = link.transport().get("resource").await?;
        self.known = believed(everything.into_data()?)?;
        let has_changed = self.show(&HashSet::new())?;
        link.is_up(true);
        *self.shared.status.lock() = HueStatus::Connected;
        Ok(has_changed)
    }

    fn look_soon(&mut self) {
        let soon = Instant::now() + self.pace.look_again;
        self.look_at.get_or_insert(soon);
    }

    /// Something has changed at the bridge.
    fn hear(&mut self, event: &HueEvent) -> Result<(), Refused> {
        let applied = self.known.apply(event);
        if applied.unknown {
            self.look_soon();
        }
        self.show(&applied.deleted.into_iter().collect())?;
        for press in presses(&self.known, event) {
            self.shown.press(&press)?;
        }
        Ok(())
    }

    fn show(&mut self, deleted: &HashSet<String>) -> Result<bool, Refused> {
        let view = View::of(&self.known, self.language);
        let outcome = self.shown.show(&view, deleted)?;
        if outcome.is_missing {
            self.look_soon();
        }
        Ok(outcome.has_changed)
    }

    /// The bridge cannot be reached, for the reason `error`.
    fn lost(&mut self, error: &HueError) -> Result<(), Refused> {
        let status = if self.certificate.is_other() {
            HueStatus::OtherBridge
        } else if matches!(error, HueError::Unauthorized(_)) {
            HueStatus::PairAgain
        } else {
            HueStatus::Away
        };
        self.shared.link.is_up(false);
        let before = std::mem::replace(&mut *self.shared.status.lock(), status);
        if before != status {
            tracing::warn!(target: "cave_home_hue", "the bridge is not there ({status:?}): {error}");
        }
        self.shown.nothing_is_known()
    }

    fn end(&mut self) {
        self.shared.link.is_up(false);
        self.shared.ways.lock().clear();
        // A home that has stopped says so, and shows nothing any more.
        let _ = self.shown.nothing_is_known();
        *self.shared.status.lock() = HueStatus::Stopped;
    }
}

/// `list` if it is everything a bridge knows. A bridge knows itself: an answer
/// without that is none, and no reason to remove a lamp.
fn believed(list: Vec<serde_json::Value>) -> HueResult<Resources> {
    let known = Resources::from_list(list);
    if known.of_type("bridge").next().is_none() {
        let error = "the bridge does not say what it knows";
        return Err(HueError::Generic(error.to_owned()));
    }
    Ok(known)
}
