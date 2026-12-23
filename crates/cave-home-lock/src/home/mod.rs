// SPDX-License-Identifier: Apache-2.0
//! The front door in the running home: locks and Openers of Nuki (ADR-016,
//! ADR-035).
//!
//! PLACEHOLDER

mod bell;
mod board;
mod bridge;
mod broker;
mod codes;
mod orders;
mod services;
mod story;
mod things;
mod words;

pub use bridge::Token;

use crate::Lang;
use crate::code::LockCode;
use board::Board;
use bridge::{Bridge, Calls, listener};
use cave_home_hub::service::ServiceHandle;
use cave_home_hub::{Home, Refused};
use cave_home_mqtt::runtime::LocalClient;
use orders::Guard;
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use things::Looks;
use tokio::net::TcpListener;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

/// Where the log lines of the adapter come from.
const LOG: &str = "cave_home_lock";

/// How many locks and Openers a home can have. There is a limit because nothing
/// else sets one: whatever is connected to the home can say that it is a lock.
pub const MAX_DEVICES: usize = 32;

/// The port of a bridge, unless somebody has changed it in the Nuki app.
pub const BRIDGE_PORT: u16 = 8080;

/// The settings of the adapter. Without any it does nothing.
#[derive(Default)]
pub struct NukiConfig {
    /// A client of the broker of the home, for the locks that are connected to it
    /// themselves.
    pub broker: Option<LocalClient>,
    /// The bridges in the network of the home.
    pub bridges: Vec<BridgeConfig>,
    /// Where this computer listens to the calls of the bridges. The bridges call
    /// the address at which they see this computer. Without it, a change is seen
    /// when the bridge is asked the next time ([`Pace::poll`]).
    pub listen: Option<SocketAddr>,
    /// The code that the household has chosen for unlocking from the home. Nobody
    /// needs it for locking.
    pub code: Option<LockCode>,
    /// The names of people, by the number a lock has for each of them. The number
    /// is in the attribute `last_action_user`.
    pub people: BTreeMap<u32, String>,
    /// The language of the names an entity gets behind that of its lock.
    pub language: Lang,
    pub pace: Pace,
}

/// A bridge in the network of the home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeConfig {
    /// Its address, or its name in the network.
    pub host: String,
    pub port: u16,
    pub token: Token,
}

/// How long the adapter waits for what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// How long after somebody has asked for it a command may still go out. Nuki
    /// recommends these ten seconds for its locks.
    pub fresh: Duration,
    /// For a lock to say that it has done something.
    pub action: Duration,
    /// For a bridge to answer another question.
    pub answer: Duration,
    /// From one question to the next for a bridge that says nothing by itself.
    pub poll: Duration,
    /// How long the last answer of a bridge counts if no other one comes.
    pub trust: Duration,
    /// How long a lock behind a bridge counts as there without a sign of it. Then
    /// it is asked itself.
    pub silence: Duration,
    /// Before the second try with a bridge that does not answer. Each pause is
    /// twice as long as the one before.
    pub first_pause: Duration,
    /// No pause is longer.
    pub longest_pause: Duration,
    /// Before the next try with a bridge that does not accept this home.
    pub refused: Duration,
    /// How often the adapter looks whether a bridge still calls this home.
    pub calls: Duration,
    /// How long no code is taken after five wrong ones in a row.
    pub wrong_codes: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            fresh: Duration::from_secs(10),
            action: Duration::from_secs(30),
            answer: Duration::from_secs(5),
            poll: Duration::from_secs(30),
            trust: Duration::from_secs(90),
            silence: Duration::from_secs(5 * 60),
            first_pause: Duration::from_secs(5),
            longest_pause: Duration::from_secs(60),
            refused: Duration::from_secs(5 * 60),
            calls: Duration::from_secs(60 * 60),
            wrong_codes: Duration::from_secs(5 * 60),
        }
    }
}

/// The locks of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop). One that is only dropped ends as well,
/// some time later.
#[derive(Debug)]
pub struct Nuki {
    stop: watch::Sender<()>,
    /// One task for the locks on the broker, one for each bridge, and one for
    /// the calls of the bridges.
    running: Vec<JoinHandle<()>>,
    /// Not among what they share: the home has them for as long as these live.
    services: [ServiceHandle; 2],
}

impl Nuki {
    /// Look after the locks in `config` and keep `home` up to date until it is
    /// stopped. It does not wait for them: a lock that is away comes into the
    /// home when it is back.
    ///
    /// It runs on the tokio runtime this is called on.
    ///
    /// # Errors
    /// [`Refused::Stopped`]: the home has stopped already.
    pub async fn start(config: NukiConfig, home: &Home) -> Result<Self, Refused> {
        let NukiConfig {
            broker,
            bridges,
            listen,
            code,
            people,
            language,
            pace,
        } = config;
        let guard = Arc::new(Guard::new(code.as_ref(), pace.wrong_codes));
        let looks = Looks {
            language,
            people,
            needs_code: guard.needs_code(),
        };
        let board = Arc::new(Mutex::new(Board::new(home.clone(), looks, guard)));
        let services = services::offer(home, &board)?;
        let (stop, stopped) = watch::channel(());
        let mut running = Vec::new();
        if let Some(client) = broker {
            // It fails if the broker has ended, and then the task ends as well.
            let _ = broker::subscribe(&client).await;
            let task = broker::run(client, board.clone(), pace, stopped.clone());
            running.push(tokio::spawn(task));
        }
        let listener = match listen.filter(|_| !bridges.is_empty()) {
            Some(address) => listen_at(address).await,
            None => None,
        };
        let calls = listener.as_ref().map(|(_, address)| Calls {
            port: address.port(),
        });
        let mut bells = listener::Bells::new();
        for (number, bridge) in bridges.into_iter().enumerate() {
            let (bridge, orders) = Bridge::new(number, bridge, pace, board.clone(), calls);
            let bell = Arc::<Notify>::default();
            bells.insert(bridge.key().to_owned(), bell.clone());
            running.push(tokio::spawn(bridge.run(orders, bell, stopped.clone())));
        }
        if let Some((listener, _)) = listener {
            let calls = listener::run(listener, Arc::new(bells), stopped);
            running.push(tokio::spawn(calls));
        }
        Ok(Self {
            stop,
            running,
            services,
        })
    }

    /// Stop looking after the locks, and wait until nothing of it runs any more.
    /// They stay in the home and are not available.
    ///
    /// If the home has been stopped before, it has ended by itself or ends now.
    pub async fn stop(self) {
        let Self {
            stop,
            running,
            services,
        } = self;
        drop(services);
        // Nobody hears it if all have ended already.
        let _ = stop.send(());
        for task in running {
            if let Err(error) = task.await {
                tracing::error!(target: LOG, "a part of the locks has ended: {error}");
            }
        }
    }
}

/// Listen at `address`. If that cannot be, the locks work without it.
async fn listen_at(address: SocketAddr) -> Option<(TcpListener, SocketAddr)> {
    match listener::open(address).await {
        Ok(listening) => Some(listening),
        Err(error) => {
            tracing::warn!(
                target: LOG,
                "the bridge of your locks cannot call your home, because `{address}` cannot be \
                 used ({error}) — changes show up a little later"
            );
            None
        }
    }
}
