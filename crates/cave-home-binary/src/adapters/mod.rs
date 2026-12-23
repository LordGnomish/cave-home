// SPDX-License-Identifier: Apache-2.0
//! Everything that brings devices and services into the home: how each adapter
//! reads its section of `configuration.yaml`, how it starts and stops, and in
//! which order.
//!
//! **An adapter is entered here**, with an [`Adapter`] in a file of its own and a
//! line in [`ALL`]. Everything else is the same for all of them:
//!
//! - They start one after the other, before the rules and the page: whoever
//!   follows what happens first, then who is there, then the devices. The next one
//!   waits a few seconds at most ([`FIRST`]): a bridge that is away holds up
//!   nobody.
//! - One that cannot start is a line in the log, and the others go on. If it may
//!   work later ([`NotNow::Later`]), it is tried again, with pauses that grow up
//!   to [`LONGEST_PAUSE`].
//! - They stop the other way round, before the home does. Each has [`LAST`] for
//!   it, and what it has not done by then is left.

mod history;
mod hue;
mod knx;
mod messages;
mod presence;
mod tasmota;

use crate::Component;
use crate::configuration::{HomeSettings, Reading};
use crate::log::log_line;
use crate::messaging::Clients;
use cave_home_configuration::Configuration;
use cave_home_hub::{BoxFuture, Home};
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

/// Every adapter, in the order in which they start.
const ALL: [Entry; 6] = [
    entry::<history::History>(),
    entry::<presence::WhoIsThere>(),
    entry::<tasmota::Tasmota>(),
    entry::<hue::Hue>(),
    entry::<knx::Knx>(),
    entry::<messages::Messages>(),
];

/// How long the start of the home waits for one adapter.
const FIRST: Duration = Duration::from_secs(3);

/// How long the stop of the home waits for one adapter. Each of them has pauses of
/// its own that are shorter.
const LAST: Duration = Duration::from_secs(10);

/// The pause before an adapter that could not start is tried again. The next one
/// is twice as long.
const FIRST_PAUSE: Duration = Duration::from_secs(1);

const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// A part of the home that brings something into it.
trait Adapter: 'static {
    /// What the log calls it: `your KNX installation`.
    const NAME: &'static str;

    /// Without this part of the plan ([`crate::bootstrap`]) it does not start.
    const COMPONENT: Component = Component::Integrations;

    /// What stands in its sections.
    type Settings: Send + Sync + 'static;

    /// It while it runs.
    type Running: Send + 'static;

    /// Reads its sections. `None` is a home without it.
    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Self::Settings>;

    /// Starts it. It does not wait for a device that is away: that is for the
    /// adapter to do while it runs.
    fn start(
        settings: &Self::Settings,
        with: &With,
    ) -> impl Future<Output = Result<Self::Running, NotNow>> + Send;

    fn stop(running: Self::Running) -> impl Future<Output = ()> + Send;
}

/// Why an adapter does not run.
#[derive(Debug)]
pub enum NotNow {
    /// It never will as things are, for this reason.
    Never(String),
    /// It is to be tried again. The reason is told once, if there is one: that
    /// nobody has paired a bridge yet is none.
    Later(Option<String>),
}

/// What an adapter is started with.
pub struct With {
    pub home: Home,
    /// The data folder.
    pub folder: PathBuf,
    /// The way to the devices that speak MQTT, if this node has one.
    pub devices: Option<Clients>,
    /// The address of this computer for the phones of the family.
    pub address: String,
    /// It takes the secrets out of what is told.
    pub hiding: Arc<Configuration>,
}

/// An adapter in the list of all of them.
struct Entry {
    component: Component,
    read: fn(&mut Reading, &HomeSettings) -> Option<Box<dyn Part>>,
}

const fn entry<A: Adapter>() -> Entry {
    Entry {
        component: A::COMPONENT,
        read: |reading, home| {
            let settings = A::read(reading, home)?;
            Some(Box::new(Ready::<A> {
                settings,
                running: None,
            }))
        },
    }
}

/// An adapter that has read its sections, whichever it is.
pub trait Part: Send {
    fn name(&self) -> &'static str;
    fn start<'p>(&'p mut self, with: &'p With) -> BoxFuture<'p, Result<(), NotNow>>;
    /// Does nothing if it does not run.
    fn stop(&mut self) -> BoxFuture<'_, ()>;
}

struct Ready<A: Adapter> {
    settings: A::Settings,
    running: Option<A::Running>,
}

impl<A: Adapter> Part for Ready<A> {
    fn name(&self) -> &'static str {
        A::NAME
    }

    fn start<'p>(&'p mut self, with: &'p With) -> BoxFuture<'p, Result<(), NotNow>> {
        Box::pin(async {
            self.running = Some(A::start(&self.settings, with).await?);
            Ok(())
        })
    }

    fn stop(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async {
            if let Some(running) = self.running.take() {
                A::stop(running).await;
            }
        })
    }
}

/// Has every adapter read its sections, those of parts that `is_there` does not
/// know as well: what is wrong is wrong. Returns those that this home has, in the
/// order in which they start.
pub fn read(
    reading: &mut Reading,
    home: &HomeSettings,
    is_there: impl Fn(Component) -> bool,
) -> Vec<Box<dyn Part>> {
    let mut parts = Vec::new();
    for entry in &ALL {
        let part = (entry.read)(reading, home);
        parts.extend(part.filter(|_| is_there(entry.component)));
    }
    parts
}

/// The adapters of a home that runs.
#[derive(Default)]
pub struct Adapters(Vec<Running>);

struct Running {
    name: &'static str,
    /// Used to end it.
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Adapters {
    /// Starts `parts`, one after the other.
    pub async fn start(parts: Vec<Box<dyn Part>>, with: With) -> Self {
        let with = Arc::new(with);
        let mut adapters = Self::default();
        for part in parts {
            let (stop, stopped) = oneshot::channel();
            let (tried, first) = oneshot::channel();
            let name = part.name();
            let task = tokio::spawn(look_after(part, with.clone(), stopped, tried));
            adapters.0.push(Running { name, stop, task });
            // Whatever has come of it, the next one can start.
            let _ = timeout(FIRST, first).await;
        }
        adapters
    }

    /// Stops them, the last one first, and waits until none of them runs any
    /// more, or has had its time.
    pub async fn stop(self) {
        for Running {
            name,
            stop,
            mut task,
        } in self.0.into_iter().rev()
        {
            let _ = stop.send(());
            if timeout(LAST, &mut task).await.is_err() {
                log_line(&format!("{name} did not end in time, and is left as it is"));
                task.abort();
            }
        }
    }
}

/// Has `part` run from now on until somebody says `stop`. It says when it has
/// `tried` to start for the first time.
async fn look_after(
    mut part: Box<dyn Part>,
    with: Arc<With>,
    mut stop: oneshot::Receiver<()>,
    tried: oneshot::Sender<()>,
) {
    let mut tried = Some(tried);
    let mut pause = FIRST_PAUSE;
    let mut told = None;
    loop {
        let started = part.start(&with).await;
        let name = part.name();
        let line = match &started {
            Ok(()) => told
                .take()
                .flatten()
                .map(|_: String| format!("{name} works now")),
            Err(NotNow::Never(why)) => Some(format!("your home starts without {name}: {why}")),
            Err(NotNow::Later(why)) => {
                let is_news = told.as_ref() != Some(why);
                told = Some(why.clone());
                why.as_ref().filter(|_| is_news).map(|why| {
                    format!("your home starts without {name}, and tries it again: {why}")
                })
            }
        };
        if let Some(line) = line {
            log_line(&with.hiding.without_secrets(&line));
        }
        if let Some(tried) = tried.take() {
            let _ = tried.send(());
        }
        match started {
            Ok(()) => break,
            Err(NotNow::Never(_)) => return,
            Err(NotNow::Later(_)) => {}
        }
        tokio::select! {
            _ = &mut stop => return,
            () = sleep(pause) => pause = (pause * 2).min(LONGEST_PAUSE),
        }
    }
    let _ = stop.await;
    part.stop().await;
}
