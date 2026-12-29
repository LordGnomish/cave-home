// SPDX-License-Identifier: Apache-2.0
//! The messages of a running home, from their start to their stop.

use super::accounts::{Accounts, AccountsError, SignIn};
use super::limits::Limits;
use super::pictures::{Pictures, TakePicture};
use super::post::{FILE_NAME, Post};
use super::server::{Server, Wanted};
use super::services::Speaker;
use super::settings::Settings;
use super::ways::Ways;
use cave_home_hub::{Context, Event, EventOrigin, Home, Refused};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet, spawn_blocking};
use tokio::time::sleep;

/// The event of a button that was pressed, as the app of Home Assistant has
/// it.
const EVENT_PRESSED: &str = "mobile_app_notification_action";

/// How often the pictures that have ended leave the memory. Nobody can fetch them
/// meanwhile.
const FORGET_EVERY: Duration = Duration::from_secs(60);

/// Why the messages of a home do not start. The sentences are for the person
/// at the hub.
#[derive(Debug, Error)]
pub enum NotifyError {
    #[error(transparent)]
    Accounts(#[from] AccountsError),
    #[error(
        "the messages of your home cannot be kept in `{}` ({reason}) — make room on the disk, and \
         make the folder writable for cave-home", path.display()
    )]
    Folder { path: PathBuf, reason: io::Error },
    #[error("messages cannot go out by `{name}`: {why} — see `other_ways` in notifications.yaml")]
    Way { name: String, why: String },
    #[error("the messages of your home cannot start: {0}")]
    Home(#[from] Refused),
}

/// The messages of a running home. They end with [`stop`](Self::stop), or
/// when this is dropped.
pub struct Notifications {
    server: Arc<Server>,
    speaker: Arc<Speaker>,
    ways: Arc<Ways>,
    closing: watch::Sender<bool>,
    /// The one who answers phones, and those who look after the time.
    answering: JoinHandle<()>,
    tasks: JoinSet<()>,
}

impl Notifications {
    /// Have `home` write to the phones of the people in `settings`, which are
    /// let in at `listener`. The files are in `folder`, that of the home.
    ///
    /// # Errors
    /// A sentence for the person at the hub.
    pub async fn start(
        home: &Home,
        folder: &Path,
        settings: Settings,
        listener: TcpListener,
        limits: Limits,
    ) -> Result<Self, NotifyError> {
        let (names, access) = (settings.accounts(), settings.access.clone());
        let (limits_for_ways, place) = (limits.clone(), folder.to_owned());
        // Passwords take their time, and so does a disk.
        let opened = spawn_blocking(move || {
            let (room, limits) = (limits_for_ways.room(), limits_for_ways);
            let accounts = Accounts::open(&place, names)?;
            let post = Post::open(&place, access.topics(), room).map_err(|reason| {
                let path = place.join(FILE_NAME);
                NotifyError::Folder { path, reason }
            })?;
            let ways = Ways::open(&place, &settings, &limits)
                .map_err(|(name, why)| NotifyError::Way { name, why })?;
            Ok::<_, NotifyError>((settings, Arc::new(accounts), Arc::new(post), Arc::new(ways)))
        });
        let opened = opened.await.map_err(|error| NotifyError::Folder {
            path: folder.to_owned(),
            reason: io::Error::other(error),
        });
        let (settings, accounts, post, ways) = opened??;
        let takes = ways.clone();
        post.forward(Box::new(move |message, audience| {
            takes.take(message, audience);
        }));
        for remark in settings.remarks() {
            tracing::warn!(target: "cave_home_notify", "{remark}");
        }
        let (closing, closes) = watch::channel(false);
        let bus = home.bus().clone();
        let answered = Box::new(move |says| {
            let mut is_heard = false;
            let mut says = Some(says);
            // In a home that has stopped nobody has a turn.
            bus.in_turn(&mut || {
                let data = says.take().unwrap_or_default();
                let (origin, context) = (EventOrigin::Remote, Context::new());
                bus.fire(Event::new(EVENT_PRESSED.to_owned(), data, origin, context));
                is_heard = true;
            });
            is_heard
        });
        let pictures = Arc::new(Pictures::new(settings.address.clone(), &limits));
        let speaker = Speaker::begin(
            home,
            post.clone(),
            pictures.clone(),
            settings.people,
            settings.no_repeats_within,
            &limits,
        )?;
        let wanted = Wanted {
            address: settings.address,
            access: settings.access,
            language: settings.language,
        };
        let server = Arc::new(Server::new(
            wanted,
            post.clone(),
            accounts,
            limits,
            answered,
            pictures.clone(),
            closes,
        ));
        let mut tasks = JoinSet::new();
        tasks.spawn(async move { post.look_after_time().await });
        tasks.spawn(async move {
            loop {
                sleep(FORGET_EVERY).await;
                pictures.forget_old();
            }
        });
        for run in ways.runs() {
            tasks.spawn(run);
        }
        Ok(Self {
            answering: tokio::spawn(server.clone().run(listener)),
            server,
            speaker,
            ways,
            closing,
            tasks,
        })
    }

    /// From now on take the pictures for messages with `take`, in the place of what
    /// took them before. Without it a message comes without the picture of a camera.
    pub fn pictures_from(&self, take: TakePicture) {
        self.server.pictures.take_with(take);
    }

    /// Give `name` a new password and a new token, when a phone is lost or a
    /// password forgotten. The ones before end at once, also for whoever is
    /// connected with them.
    ///
    /// # Errors
    /// There is nobody with this name, or it cannot be kept. Nothing has
    /// changed then.
    pub async fn renew_sign_in(&self, name: &str) -> Result<SignIn, AccountsError> {
        let (accounts, name) = (self.server.accounts.clone(), name.to_owned());
        let renewed = spawn_blocking(move || accounts.renew(&name)).await;
        renewed.map_err(|error| AccountsError::NoSecret(error.to_string()))?
    }

    /// How many devices are connected.
    #[must_use]
    pub fn connections(&self) -> usize {
        self.server.connections()
    }

    /// Stop, and wait until everything is on the disk.
    pub async fn stop(mut self) {
        self.speaker.end();
        let _ = self.closing.send(true);
        let _ = (&mut self.answering).await;
        self.tasks.shutdown().await;
        let (post, ways) = (self.server.post.clone(), self.ways.clone());
        let closed = spawn_blocking(move || {
            post.close();
            ways.close();
        });
        let _ = closed.await;
    }
}
